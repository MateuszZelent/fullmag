"""Cross-platform pure-stdlib ECMA-376 16:9 OOXML ``.pptx`` scientific presentation exporter.

Implements Task 19 of the Magnetic Textures master plan, ``docs/specs/frontend-v2/35`` (§4–5),
and ``docs/physics/1080`` without Microsoft PowerPoint COM or ``lxml`` C-extension dependencies:

- Pure-stdlib ECMA-376 Open Packaging Conventions (``zipfile`` + ``xml.etree.ElementTree``)
  generating standards-compliant 16:9 (``13.333333" x 7.5"`` = ``12192000 x 6858000`` EMU)
  presentations with ``publication_light`` (Catppuccin Latte) and ``presentation_dark``
  (Catppuccin Mocha) themes.
- 7 canonical sections:
  1. Title & Provenance (``requested`` vs ``resolved`` execution, material, geometry, SHA)
  2. Equilibrium State & Topology (2D ``m_0`` vector/``m_z`` render + radial profile + invariants table)
  3. Excitation Spectrum & Multiplets (``chi_+-''(f)`` / ``D_CD(f)`` + ``f(n_r, m)`` multiplets & doublets)
  4. Mode Classification Table (paginated at ``<= 14`` mode rows per slide)
  5. Deep-Dive 2x2 Mode / Core Cards (amplitude, masked twilight phase, polar ``(r, phi)``, radial ``|c_m(r)|`` + ``w_m``, plus optional ``ui_capture`` panel)
  6. Nonlinear Dynamics, Thiele, Lattice, Waveguide, Series & 3MS (omitted cleanly with manifest reason when optional data is absent)
  7. Scope of Validity, Limitations (``ANALYTIC MODEL``, ``APPROXIMATE``, ``NOT VERIFIED``) & DOI Bibliography
- Strict provenance separation of ``data_render`` (*"render z zapisanych danych"*) vs
  ``ui_capture`` (*"zrzut widoku UI"*), presenter notes with physical commentary + JSON
  provenance + reproducible Python script, atomic ``<out>.staging.<pid>.pptx`` write + full
  ZIP/XML/relationship/notes/PNG-header/SHA-256 verification before ``os.replace``, path-traversal
  & symlink & implicit-overwrite refusal, and multi-run parameter-series summary builder.
"""

from __future__ import annotations

import base64
from collections.abc import Mapping, Sequence
from dataclasses import dataclass, field, replace
from datetime import datetime, timezone
import hashlib
import io
import json
import math
import os
from pathlib import Path
import posixpath
import uuid
import xml.etree.ElementTree as ET
from xml.sax.saxutils import escape as xml_escape
import zipfile
from typing import TYPE_CHECKING, Any, Literal

import numpy as np
from numpy.typing import NDArray

if TYPE_CHECKING:
    from matplotlib.figure import Figure


def _require_matplotlib() -> tuple[Any, Any]:
    try:
        from matplotlib.backends.backend_agg import FigureCanvasAgg
        from matplotlib.figure import Figure
    except ImportError as exc:
        raise ImportError(
            "PPTX figure rendering requires matplotlib (`pip install fullmag[reports]`)."
        ) from exc
    return Figure, FigureCanvasAgg


def _require_pil_image() -> Any:
    try:
        from PIL import Image
    except ImportError as exc:
        raise ImportError(
            "PPTX PNG verification requires Pillow (`pip install fullmag[reports]`)."
        ) from exc
    return Image

SLIDE_WIDTH_EMU: int = 12_192_000   # 13.3333333333 in * 914400 EMU/in (exact 16:9)
SLIDE_HEIGHT_EMU: int = 6_858_000   # 7.5 in * 914400 EMU/in
NOTES_WIDTH_EMU: int = 6_858_000
NOTES_HEIGHT_EMU: int = 9_144_000
MAX_MODE_ROWS_PER_SLIDE: int = 14
PNG_SIGNATURE: bytes = b"\x89PNG\r\n\x1a\n"

PROVENANCE_JSON_BEGIN = "--- PROVENANCE JSON ---"
PROVENANCE_JSON_END = "--- END PROVENANCE JSON ---"

CAPTION_DATA_RENDER = "render z zapisanych danych"
CAPTION_UI_CAPTURE = "zrzut widoku UI"

PptxThemeLiteral = Literal["publication_light", "presentation_dark"]
PlotProvenanceKindLiteral = Literal["data_render", "ui_capture"]
SectionIdLiteral = Literal[
    "title_provenance",
    "equilibrium_topology",
    "spectrum_multiplets",
    "mode_table",
    "deep_dive_cards",
    "nonlinear_dynamics",
    "limitations_bibliography",
]
CorrespondenceRuleLiteral = Literal[
    "quantum_numbers_nr_m",
    "nearest_initial_position",
    "single_core",
]

ALL_SECTIONS_ORDERED: tuple[SectionIdLiteral, ...] = (
    "title_provenance",
    "equilibrium_topology",
    "spectrum_multiplets",
    "mode_table",
    "deep_dive_cards",
    "nonlinear_dynamics",
    "limitations_bibliography",
)

PRIMARY_BIBLIOGRAPHY_1080: tuple[str, ...] = (
    "A. A. Thiele, Phys. Rev. Lett. 30, 230 (1973) — https://doi.org/10.1103/PhysRevLett.30.230",
    "B. Berg, M. Lüscher, Nucl. Phys. B 190, 412 (1981) — https://doi.org/10.1016/0550-3213(81)90568-X",
    "B. A. Ivanov, C. E. Zaspel, Phys. Rev. Lett. 94, 027205 (2005) — https://doi.org/10.1103/PhysRevLett.94.027205",
    "B. Van Waeyenberge et al., Nature 444, 461 (2006) — https://doi.org/10.1038/nature05240",
    "K. Y. Guslienko, A. N. Slavin et al., Phys. Rev. Lett. 101, 247203 (2008) — https://doi.org/10.1103/PhysRevLett.101.247203",
    "A. Slavin, V. Tiberkevich, IEEE Trans. Magn. 45, 1875 (2009) — https://doi.org/10.1109/TMAG.2008.2009935",
    "M. Mochizuki, Phys. Rev. Lett. 108, 017601 (2012) — https://doi.org/10.1103/PhysRevLett.108.017601",
    "F. Büttner et al., Nature Phys. 11, 225 (2015) — https://doi.org/10.1038/nphys3234",
    "V. P. Kravchuk et al., Phys. Rev. B 97, 064403 (2018) — https://doi.org/10.1103/PhysRevB.97.064403",
    "K. Schultheiss et al., Phys. Rev. Lett. 122, 097202 (2019) — https://doi.org/10.1103/PhysRevLett.122.097202",
    "L. Körber et al., Phys. Rev. Lett. 125, 207203 (2020) — https://doi.org/10.1103/PhysRevLett.125.207203",
    "R. Verba et al., Phys. Rev. B 103, 014413 (2021) — https://doi.org/10.1103/PhysRevB.103.014413",
)


@dataclass(frozen=True)
class _ThemePalette:
    bg_hex: str
    surface_hex: str
    header_bg_hex: str
    border_hex: str
    text_hex: str
    muted_hex: str
    accent_hex: str
    accent2_hex: str
    good_hex: str
    warn_hex: str
    mpl_bg: str
    mpl_panel: str
    mpl_fg: str
    mpl_grid: str
    mpl_accent1: str
    mpl_accent2: str
    mpl_accent3: str


_THEMES: dict[str, _ThemePalette] = {
    "publication_light": _ThemePalette(
        bg_hex="FFFFFF",
        surface_hex="EFF1F5",
        header_bg_hex="DCE0E8",
        border_hex="BCC0CC",
        text_hex="4C4F69",
        muted_hex="6C6F85",
        accent_hex="1E66F5",
        accent2_hex="8839EF",
        good_hex="40A02B",
        warn_hex="DF8E1D",
        mpl_bg="#FFFFFF",
        mpl_panel="#F6F8FB",
        mpl_fg="#4C4F69",
        mpl_grid="#CCD0DA",
        mpl_accent1="#1E66F5",
        mpl_accent2="#D20F39",
        mpl_accent3="#8839EF",
    ),
    "presentation_dark": _ThemePalette(
        bg_hex="1E1E2E",
        surface_hex="181825",
        header_bg_hex="313244",
        border_hex="45475A",
        text_hex="CDD6F4",
        muted_hex="A6ADC8",
        accent_hex="89B4FA",
        accent2_hex="CBA6F7",
        good_hex="A6E3A1",
        warn_hex="F9E2AF",
        mpl_bg="#1E1E2E",
        mpl_panel="#181825",
        mpl_fg="#CDD6F4",
        mpl_grid="#45475A",
        mpl_accent1="#89B4FA",
        mpl_accent2="#F38BA8",
        mpl_accent3="#CBA6F7",
    ),
}


def _inch(val: float) -> int:
    return int(round(val * 914_400.0))


# ── Public Configuration, Attachments, Series & Receipt Dataclasses ──────────


@dataclass(frozen=True)
class PptxReportConfig:
    """Configuration for OOXML 16:9 presentation generation (1080 §5.2 & Spec 35 §5)."""

    theme: PptxThemeLiteral = "publication_light"
    overwrite: bool = False
    include_sections: tuple[SectionIdLiteral, ...] = ALL_SECTIONS_ORDERED
    template_pptx_path: str | Path | None = None
    dpi: int = 160

    def __post_init__(self) -> None:
        if self.theme not in {"publication_light", "presentation_dark"}:
            raise ValueError(
                f"theme must be 'publication_light' or 'presentation_dark', got {self.theme!r}"
            )
        if type(self.overwrite) is not bool:
            raise ValueError("overwrite must be a boolean")
        unknown = set(self.include_sections) - set(ALL_SECTIONS_ORDERED)
        if unknown or not self.include_sections:
            raise ValueError(f"invalid or empty include_sections: {self.include_sections!r}")
        if isinstance(self.dpi, bool) or not (96 <= int(self.dpi) <= 600):
            raise ValueError("dpi must lie in [96, 600]")


@dataclass(frozen=True)
class UiCaptureAttachment:
    """Verified UI viewport screenshot attachment explicitly marked ``kind='ui_capture'``."""

    slot_id: str
    label: str
    png_bytes: bytes | None = None
    png_base64: str | None = None
    sha256: str | None = None
    target_mode_id: str | None = None

    def resolve_verified_bytes(self) -> tuple[bytes, str, int, int]:
        if self.png_bytes is not None:
            raw = bytes(self.png_bytes)
        elif self.png_base64 is not None:
            raw = base64.b64decode(self.png_base64, validate=True)
        else:
            raise ValueError(
                f"UiCaptureAttachment {self.slot_id!r} requires png_bytes or png_base64"
            )
        if not raw.startswith(PNG_SIGNATURE):
            raise ValueError(
                f"UiCaptureAttachment {self.slot_id!r} does not have a valid PNG header"
            )
        actual_sha = hashlib.sha256(raw).hexdigest()
        if self.sha256 is not None and self.sha256.strip().lower() != actual_sha:
            raise ValueError(
                f"UiCaptureAttachment {self.slot_id!r} SHA-256 mismatch: "
                f"expected {self.sha256!r}, got {actual_sha!r}"
            )
        image_mod = _require_pil_image()
        with image_mod.open(io.BytesIO(raw)) as im:
            im.verify()
        with image_mod.open(io.BytesIO(raw)) as im2:
            w, h = im2.size
        if w < 16 or h < 16:
            raise ValueError(
                f"UiCaptureAttachment {self.slot_id!r} dimensions ({w}x{h}) are too small"
            )
        return raw, actual_sha, int(w), int(h)


@dataclass(frozen=True)
class PlotProvenanceRecord:
    """Per-image provenance record distinguishing ``data_render`` from ``ui_capture``."""

    slot_id: str
    media_name: str
    kind: PlotProvenanceKindLiteral
    caption: str
    sha256: str
    width_px: int
    height_px: int

    def __post_init__(self) -> None:
        if self.kind == "data_render":
            if CAPTION_UI_CAPTURE in self.caption or CAPTION_DATA_RENDER not in self.caption:
                raise ValueError(
                    "data_render figure must carry 'render z zapisanych danych' and NEVER 'zrzut widoku UI'"
                )
        elif self.kind == "ui_capture":
            if CAPTION_DATA_RENDER in self.caption or CAPTION_UI_CAPTURE not in self.caption:
                raise ValueError(
                    "ui_capture figure must carry 'zrzut widoku UI' and NEVER 'render z zapisanych danych'"
                )
        else:
            raise ValueError(f"Invalid plot_provenance.kind {self.kind!r}")


@dataclass(frozen=True)
class PptxIntegrityAuditResult:
    """Verification certificate returned by ``verify_pptx_integrity``."""

    verified_zip_integrity: bool
    slide_count: int
    notes_count: int
    embedded_image_count: int
    sha256: str
    size_bytes: int
    image_sha256_by_part: dict[str, str]


@dataclass(frozen=True)
class TopologicalPptxExportReceipt:
    """Export receipt matching Spec 35 ``TopologicalPptxExportReceiptV2``."""

    schema_version: Literal["fullmag.topological_report_pptx.v1"]
    report_id: str
    download_path: str
    output_path: str
    size_bytes: int
    sha256: str
    slide_count: int
    notes_count: int
    embedded_image_count: int
    verified_zip_integrity: bool
    theme: PptxThemeLiteral
    plot_provenance_summary: dict[str, int]
    omitted_sections: dict[str, str]
    warnings: tuple[str, ...] = ()


# ── Multi-Run Parameter-Series Summary Builder (Task 19) ─────────────────────


@dataclass(frozen=True)
class ParameterSeriesCaseInput:
    """One run in a parametric sweep (current, field, DMI, frequency, width, spacing, thermal seed)."""

    case_id: str
    parameter_value_si: float
    parameter_unit_si: str
    mode_result: Any | None = None
    core_center_xy_m: tuple[float, float] | None = None
    mean_velocity_m_s: tuple[float, float] | None = None
    error_message: str | None = None


@dataclass(frozen=True)
class ParameterSeriesValidCase:
    """Validated and parameter-sorted sweep entry."""

    case_id: str
    parameter_value_si: float
    q_top: float | None
    tracked_frequencies_hz: dict[str, float]
    mean_speed_m_s: float | None


@dataclass(frozen=True)
class ParameterSeriesFailedCase:
    """Isolated failed sweep case retained without discarding valid sibling runs."""

    case_id: str
    parameter_value_si: float
    reason: str


@dataclass(frozen=True)
class TextureParameterSeriesSummary:
    """Ordered multi-run parameter-series summary with explicit correspondence rule."""

    parameter_name: str
    parameter_unit_si: str
    correspondence_rule: CorrespondenceRuleLiteral
    valid_cases: tuple[ParameterSeriesValidCase, ...]
    failed_cases: tuple[ParameterSeriesFailedCase, ...]


def build_texture_parameter_series_summary(
    *,
    parameter_name: str,
    parameter_unit_si: str,
    cases: Sequence[ParameterSeriesCaseInput],
    correspondence_rule: CorrespondenceRuleLiteral = "quantum_numbers_nr_m",
) -> TextureParameterSeriesSummary:
    """Order and cross-match a multi-run parameter sweep while isolating single-run failures."""
    if not parameter_name or not parameter_name.strip():
        raise ValueError("parameter_name must be non-empty")
    if not parameter_unit_si or not parameter_unit_si.strip():
        raise ValueError("parameter_unit_si must be non-empty")
    if correspondence_rule not in {
        "quantum_numbers_nr_m",
        "nearest_initial_position",
        "single_core",
    }:
        raise ValueError(f"Unsupported correspondence_rule {correspondence_rule!r}")
    if not cases:
        raise ValueError("cases must contain at least one ParameterSeriesCaseInput")

    unit_expected = parameter_unit_si.strip()
    valid_list: list[ParameterSeriesValidCase] = []
    failed_list: list[ParameterSeriesFailedCase] = []

    for c in cases:
        if c.parameter_unit_si.strip() != unit_expected:
            raise ValueError(
                f"Case {c.case_id!r} has inconsistent parameter unit {c.parameter_unit_si!r} != {unit_expected!r}"
            )
        if not math.isfinite(c.parameter_value_si):
            raise ValueError(f"Case {c.case_id!r} has non-finite parameter_value_si")

        if c.error_message is not None:
            failed_list.append(
                ParameterSeriesFailedCase(
                    case_id=c.case_id,
                    parameter_value_si=float(c.parameter_value_si),
                    reason=str(c.error_message),
                )
            )
            continue

        if c.mode_result is None and c.mean_velocity_m_s is None and c.core_center_xy_m is None:
            failed_list.append(
                ParameterSeriesFailedCase(
                    case_id=c.case_id,
                    parameter_value_si=float(c.parameter_value_si),
                    reason="Missing mode_result and trajectory observables",
                )
            )
            continue

        q_val: float | None = None
        freq_map: dict[str, float] = {}
        if c.mode_result is not None:
            inv = getattr(c.mode_result, "texture_invariants", None)
            if inv is not None:
                q_val = float(getattr(inv, "Q", 0.0))
            for m_rec in getattr(c.mode_result, "modes", ()):
                if correspondence_rule == "quantum_numbers_nr_m":
                    if getattr(m_rec, "classification_status", "") == "classified":
                        key = f"({m_rec.n_r},{m_rec.m:+d})"
                        freq_map.setdefault(key, float(m_rec.frequency_hz))
                else:
                    freq_map[str(m_rec.mode_id)] = float(m_rec.frequency_hz)

        spd = (
            float(math.hypot(c.mean_velocity_m_s[0], c.mean_velocity_m_s[1]))
            if c.mean_velocity_m_s is not None
            else None
        )
        valid_list.append(
            ParameterSeriesValidCase(
                case_id=c.case_id,
                parameter_value_si=float(c.parameter_value_si),
                q_top=q_val,
                tracked_frequencies_hz=freq_map,
                mean_speed_m_s=spd,
            )
        )

    valid_list.sort(key=lambda item: (item.parameter_value_si, item.case_id))
    failed_list.sort(key=lambda item: (item.parameter_value_si, item.case_id))
    return TextureParameterSeriesSummary(
        parameter_name=parameter_name.strip(),
        parameter_unit_si=unit_expected,
        correspondence_rule=correspondence_rule,
        valid_cases=tuple(valid_list),
        failed_cases=tuple(failed_list),
    )


# ── Path & Template Security Gates ───────────────────────────────────────────


def _validate_safe_output_path(
    output_path: str | Path,
    *,
    overwrite: bool,
    allowed_root: str | Path | None = None,
) -> Path:
    raw_path = Path(output_path)
    if ".." in raw_path.parts:
        raise ValueError(
            f"Path traversal ('..') is forbidden in report output_path: {output_path!r}"
        )
    if raw_path.suffix.lower() != ".pptx":
        raise ValueError(f"output_path must end with '.pptx', got {output_path!r}")

    canonical_root: Path | None = None
    if allowed_root is not None:
        root_p = Path(allowed_root)
        if ".." in root_p.parts:
            raise ValueError("allowed_root must not contain '..'")
        canonical_root = root_p.resolve(strict=True)

    # Check every existing ancestor (down to canonical_root when bounded) and target for symlinks before resolving
    abs_unres = Path(os.path.abspath(str(raw_path)))
    probe = abs_unres
    while True:
        if canonical_root is not None and probe == canonical_root:
            break
        if probe.is_symlink():
            raise ValueError(
                f"Path contains forbidden symlink component {str(probe)!r} in report output_path"
            )
        if probe.parent == probe:
            break
        probe = probe.parent

    parent_dir = abs_unres.parent
    if not parent_dir.is_dir():
        raise ValueError(f"Report output parent directory does not exist: {str(parent_dir)!r}")

    canonical_parent = parent_dir.resolve(strict=True)
    if canonical_root is not None and not canonical_parent.is_relative_to(canonical_root):
        raise ValueError(
            f"Resolved report directory {str(canonical_parent)!r} is outside allowed_root {str(canonical_root)!r}"
        )

    final_path = canonical_parent / abs_unres.name
    if final_path.exists() and not overwrite:
        raise FileExistsError(
            f"Refusing implicit overwrite of existing report {str(final_path)!r} (set overwrite=True)"
        )
    return final_path


def _validate_optional_template_16x9(
    template_path: str | Path,
    *,
    allowed_root: str | Path | None = None,
) -> None:
    tp = Path(template_path)
    if ".." in tp.parts or tp.is_symlink():
        raise ValueError(f"Unsafe template_pptx_path: {template_path!r}")
    resolved = tp.resolve(strict=True)
    if allowed_root is not None and not resolved.is_relative_to(
        Path(allowed_root).resolve(strict=True)
    ):
        raise ValueError("template_pptx_path escapes allowed_root")
    if not zipfile.is_zipfile(resolved):
        raise ValueError("template_pptx_path is not a valid OOXML ZIP archive")
    with zipfile.ZipFile(resolved, "r") as zf:
        pres_root = ET.fromstring(zf.read("ppt/presentation.xml"))
        ns = {"p": "http://schemas.openxmlformats.org/presentationml/2006/main"}
        sz = pres_root.find("p:sldSz", ns)
        if sz is None or int(sz.attrib.get("cx", "0")) != SLIDE_WIDTH_EMU or int(
            sz.attrib.get("cy", "0")
        ) != SLIDE_HEIGHT_EMU:
            raise ValueError("template_pptx_path does not have required 16:9 (12192000 x 6858000 EMU) dimensions")


# ── Thread-Safe High-DPI Matplotlib Renderers (data_render) ──────────────────


def _style_ax(ax: Any, pal: _ThemePalette) -> None:
    ax.set_facecolor(pal.mpl_panel)
    ax.tick_params(colors=pal.mpl_fg, labelsize=8.5)
    ax.xaxis.label.set_color(pal.mpl_fg)
    ax.yaxis.label.set_color(pal.mpl_fg)
    ax.title.set_color(pal.mpl_fg)
    for spine in ax.spines.values():
        spine.set_edgecolor(pal.mpl_grid)
    ax.grid(True, color=pal.mpl_grid, alpha=0.35, linewidth=0.6)


def _finalize_png(fig: Figure, pal: _ThemePalette, dpi: int) -> tuple[bytes, str, int, int]:
    _, figure_canvas_agg = _require_matplotlib()
    image_mod = _require_pil_image()
    figure_canvas_agg(fig)
    buf = io.BytesIO()
    fig.savefig(
        buf,
        format="png",
        dpi=dpi,
        facecolor=pal.mpl_bg,
        edgecolor="none",
        bbox_inches="tight",
        pad_inches=0.08,
    )
    raw = buf.getvalue()
    sha = hashlib.sha256(raw).hexdigest()
    with image_mod.open(io.BytesIO(raw)) as im:
        w, h = im.size
    return raw, sha, int(w), int(h)


def _render_equilibrium_figure(
    m0: NDArray[np.floating] | None,
    x_coords_m: NDArray[np.floating] | None,
    y_coords_m: NDArray[np.floating] | None,
    active_mask: NDArray[np.bool_] | None,
    invariants: Any,
    pal: _ThemePalette,
    dpi: int,
) -> tuple[bytes, str, int, int]:
    figure_cls, _ = _require_matplotlib()
    fig = figure_cls(figsize=(7.6, 3.8), dpi=dpi, facecolor=pal.mpl_bg)
    ax1, ax2 = fig.subplots(1, 2)
    _style_ax(ax1, pal)
    _style_ax(ax2, pal)

    if m0 is not None and x_coords_m is not None and y_coords_m is not None:
        arr = np.asarray(m0, dtype=np.float64)
        if arr.ndim == 4:
            arr = arr[arr.shape[0] // 2]
        x1 = np.asarray(x_coords_m, dtype=np.float64)
        y1 = np.asarray(y_coords_m, dtype=np.float64)
        if x1.ndim == 1 and y1.ndim == 1:
            xx, yy = np.meshgrid(x1, y1, indexing="xy")
        else:
            xx, yy = x1, y1
        mask = (
            np.ones(arr.shape[:2], dtype=bool)
            if active_mask is None
            else (
                np.asarray(active_mask, dtype=bool)[0]
                if np.asarray(active_mask).ndim == 3
                else np.asarray(active_mask, dtype=bool)
            )
        )
        mz_disp = np.where(mask, arr[..., 2], np.nan)
        im = ax1.pcolormesh(
            xx * 1e9,
            yy * 1e9,
            mz_disp,
            cmap="RdBu_r",
            vmin=-1.0,
            vmax=1.0,
            shading="auto",
        )
        cb = fig.colorbar(im, ax=ax1, fraction=0.046, pad=0.04)
        cb.ax.tick_params(colors=pal.mpl_fg, labelsize=7.5)
        cb.set_label("m_z [1]", color=pal.mpl_fg, fontsize=8)

        step_q = max(1, min(arr.shape[0], arr.shape[1]) // 14)
        ax1.quiver(
            xx[::step_q, ::step_q] * 1e9,
            yy[::step_q, ::step_q] * 1e9,
            np.where(mask[::step_q, ::step_q], arr[::step_q, ::step_q, 0], np.nan),
            np.where(mask[::step_q, ::step_q], arr[::step_q, ::step_q, 1], np.nan),
            color=pal.mpl_fg,
            alpha=0.75,
            scale=22,
        )
        ax1.set_aspect("equal")
        ax1.set_xlabel("x [nm]", fontsize=8.5)
        ax1.set_ylabel("y [nm]", fontsize=8.5)
        ax1.set_title("Równowaga m_0(x, y)", fontsize=9.5, fontweight="bold")

        # Radial profile m_z(r)
        cx, cy = invariants.center_xy_m
        rr = np.hypot(xx[mask] - cx, yy[mask] - cy) * 1e9
        mz_pts = arr[..., 2][mask]
        order = np.argsort(rr)
        nb = min(40, max(8, rr.size // 12))
        bins = np.linspace(0.0, float(np.max(rr)), nb + 1)
        idx_b = np.digitize(rr[order], bins) - 1
        r_bin, mz_bin = [], []
        for b in range(nb):
            sel = idx_b == b
            if np.any(sel):
                r_bin.append(float(np.mean(rr[order][sel])))
                mz_bin.append(float(np.mean(mz_pts[order][sel])))
        ax2.plot(r_bin, mz_bin, color=pal.mpl_accent1, lw=2.0, label="m_z(r)")
        ax2.axvline(
            invariants.core_radius_m * 1e9,
            color=pal.mpl_accent2,
            ls="--",
            lw=1.2,
            label=f"r_core = {invariants.core_radius_m*1e9:.1f} nm",
        )
        ax2.set_ylim(-1.08, 1.08)
        ax2.set_xlabel("r [nm]", fontsize=8.5)
        ax2.set_ylabel("m_z [1]", fontsize=8.5)
        ax2.set_title("Profil radialny rdzenia", fontsize=9.5, fontweight="bold")
        ax2.legend(fontsize=7.5, facecolor=pal.mpl_panel, labelcolor=pal.mpl_fg)
    else:
        r_nm = np.linspace(0.0, max(40.0, invariants.core_radius_m * 4e9), 120)
        rc_nm = max(5.0, invariants.core_radius_m * 1e9)
        ax1.plot(r_nm, invariants.P * np.exp(-0.5 * (r_nm / rc_nm) ** 2), color=pal.mpl_accent1, lw=2)
        ax1.set_title("Profil rdzenia równowagi", fontsize=9.5)
        ax2.bar(["Q", "P", "C", "W"], [invariants.Q, invariants.P, invariants.C, invariants.W], color=pal.mpl_accent3)
        ax2.set_title("Inwarianty topologiczne", fontsize=9.5)

    fig.tight_layout()
    return _finalize_png(fig, pal, dpi)


def _render_spectrum_and_multiplets_figure(
    mode_result: Any,
    circular_dichroism: Any | None,
    pal: _ThemePalette,
    dpi: int,
) -> tuple[bytes, str, int, int]:
    figure_cls, _ = _require_matplotlib()
    fig = figure_cls(figsize=(11.4, 4.3), dpi=dpi, facecolor=pal.mpl_bg)
    ax1, ax2 = fig.subplots(1, 2)
    _style_ax(ax1, pal)
    _style_ax(ax2, pal)

    if circular_dichroism is not None:
        f_ghz = np.asarray(circular_dichroism.frequencies_hz, dtype=np.float64) * 1e-9
        ax1.plot(
            f_ghz,
            circular_dichroism.chi_minus_imag_loss,
            color=pal.mpl_accent1,
            lw=1.8,
            label="χ''_- (CCW)",
        )
        ax1.plot(
            f_ghz,
            circular_dichroism.chi_plus_imag_loss,
            color=pal.mpl_accent2,
            lw=1.8,
            label="χ''_+ (CW)",
        )
        ax1.set_xlabel("f [GHz]", fontsize=9)
        ax1.set_ylabel("χ''_± [1]", fontsize=9)
        ax1.set_title("Podatność kołowa i absorpcja RF", fontsize=10, fontweight="bold")
        ax1.legend(fontsize=8, facecolor=pal.mpl_panel, labelcolor=pal.mpl_fg)
    else:
        freqs = [m.frequency_hz * 1e-9 for m in mode_result.modes]
        etas = [m.core_localization_eta for m in mode_result.modes]
        ax1.stem(freqs, etas, linefmt="-", markerfmt="o", basefmt=" ")
        ax1.set_xlabel("f [GHz]", fontsize=9)
        ax1.set_ylabel("Lokalizacja rdzeniowa η_core [1]", fontsize=9)
        ax1.set_title("Widmo modów i lokalizacja η_core", fontsize=10, fontweight="bold")

    # Right panel: f(n_r, m) multiplet branches + hybrid hollow diamonds + doublet brackets
    by_nr: dict[int, list[tuple[int, float]]] = {}
    hyb_m: list[int] = []
    hyb_f: list[float] = []
    for rec in mode_result.modes:
        if rec.classification_status == "classified":
            by_nr.setdefault(int(rec.n_r), []).append((int(rec.m), rec.frequency_hz * 1e-9))
        else:
            hyb_m.append(int(rec.m))
            hyb_f.append(rec.frequency_hz * 1e-9)

    branch_colors = [pal.mpl_accent1, pal.mpl_accent2, pal.mpl_accent3, "#40A02B"]
    for idx_b, nr_key in enumerate(sorted(by_nr.keys())):
        pts = sorted(by_nr[nr_key], key=lambda item: item[0])
        col = branch_colors[idx_b % len(branch_colors)]
        ax2.plot(
            [p[0] for p in pts],
            [p[1] for p in pts],
            marker="o",
            lw=1.6,
            color=col,
            label=f"n_r = {nr_key}",
        )
    if hyb_m:
        ax2.scatter(
            hyb_m,
            hyb_f,
            marker="D",
            facecolors="none",
            edgecolors=pal.mpl_fg,
            s=48,
             linewidths=1.4,
            label="hybrid_unclassified",
        )
    for dbl in getattr(mode_result, "doublets", ())[:4]:
        ax2.plot(
            [-dbl.abs_m, +dbl.abs_m],
            [dbl.frequency_minus_hz * 1e-9, dbl.frequency_plus_hz * 1e-9],
            ls="--",
            lw=1.0,
            color=pal.mpl_fg,
            alpha=0.6,
        )
    ax2.set_xlabel("Lokalny indeks azymutalny m [1]", fontsize=9)
    ax2.set_ylabel("f [GHz]", fontsize=9)
    ax2.set_title("Multiplety azymutalne f(n_r, m)", fontsize=10, fontweight="bold")
    ax2.legend(fontsize=7.5, facecolor=pal.mpl_panel, labelcolor=pal.mpl_fg)

    fig.tight_layout()
    return _finalize_png(fig, pal, dpi)


def _render_mode_deep_dive_2x2_figure(
    rec: Any,
    pal: _ThemePalette,
    dpi: int,
    *,
    compact_width: bool = False,
) -> tuple[bytes, str, int, int]:
    figure_cls, _ = _require_matplotlib()
    fig_w = 7.4 if compact_width else 11.4
    fig = figure_cls(figsize=(fig_w, 4.4), dpi=dpi, facecolor=pal.mpl_bg)
    axes = fig.subplots(2, 2)
    for row in axes:
        for ax in row:
            _style_ax(ax, pal)

    pm = getattr(rec, "polar_map", None)
    rp = getattr(rec, "radial_profile", None)

    if pm is not None:
        r_nm = np.asarray(pm.r_m, dtype=np.float64) * 1e9
        phi_rad = np.asarray(pm.varphi_rad, dtype=np.float64)
        if r_nm.size >= 2:
            r_edges = np.empty(r_nm.size + 1, dtype=np.float64)
            r_edges[1:-1] = 0.5 * (r_nm[:-1] + r_nm[1:])
            r_edges[0] = max(0.0, r_nm[0] - 0.5 * (r_nm[1] - r_nm[0]))
            r_edges[-1] = r_nm[-1] + 0.5 * (r_nm[-1] - r_nm[-2])
        else:
            r0 = float(r_nm[0]) if r_nm.size == 1 else 1.0
            r_edges = np.array([max(0.0, r0 - 0.5), r0 + 0.5], dtype=np.float64)
        if phi_rad.size >= 2:
            phi_edges = np.empty(phi_rad.size + 1, dtype=np.float64)
            phi_edges[1:-1] = 0.5 * (phi_rad[:-1] + phi_rad[1:])
            phi_edges[0] = phi_rad[0] - 0.5 * (phi_rad[1] - phi_rad[0])
            phi_edges[-1] = phi_rad[-1] + 0.5 * (phi_rad[-1] - phi_rad[-2])
        else:
            p0 = float(phi_rad[0]) if phi_rad.size == 1 else 0.0
            phi_edges = np.array([p0 - math.pi, p0 + math.pi], dtype=np.float64)

        rr_e, pp_e = np.meshgrid(r_edges, phi_edges, indexing="xy")
        xx_e = rr_e * np.cos(pp_e)
        yy_e = rr_e * np.sin(pp_e)

        # (a) Spatial amplitude |m~(x, y)| + radial node circles
        axes[0, 0].pcolormesh(xx_e, yy_e, pm.amplitude, cmap="inferno", shading="flat")
        for rn in getattr(rec, "radial_nodes_m", ()):
            ang = np.linspace(0.0, 2.0 * math.pi, 90)
            axes[0, 0].plot(rn * 1e9 * np.cos(ang), rn * 1e9 * np.sin(ang), ls="--", lw=1.0, color="#FFFFFF")
        axes[0, 0].set_aspect("equal")
        axes[0, 0].set_title(f"(a) |m̃| ({rec.mode_id})", fontsize=8.5, fontweight="bold")
        axes[0, 0].set_xlabel("x [nm]", fontsize=7.5)
        axes[0, 0].set_ylabel("y [nm]", fontsize=7.5)

        # (b) Amplitude-masked cyclic twilight phase
        amp_peak = float(np.nanmax(pm.amplitude)) if pm.amplitude.size else 0.0
        phase_raw = np.angle(pm.psi_complex)
        phase = (
            np.where(pm.amplitude >= 0.05 * amp_peak, phase_raw, np.nan)
            if amp_peak > 0.0
            else phase_raw
        )
        axes[0, 1].pcolormesh(
            xx_e,
            yy_e,
            phase,
            cmap="twilight",
            vmin=-math.pi,
            vmax=math.pi,
            shading="flat",
        )
        axes[0, 1].set_aspect("equal")
        axes[0, 1].set_title("(b) Faza arg(ψ̃) [twilight]", fontsize=8.5, fontweight="bold")
        axes[0, 1].set_xlabel("x [nm]", fontsize=7.5)

        # (c) Unwrapped polar map (r, varphi)
        axes[1, 0].pcolormesh(r_edges, phi_edges, np.abs(pm.psi_complex), cmap="inferno", shading="flat")
        for rn in getattr(rec, "radial_nodes_m", ()):
            axes[1, 0].axvline(rn * 1e9, ls="--", lw=1.0, color="#FFFFFF")
        axes[1, 0].set_title("(c) Rozwinięcie (r, φ)", fontsize=8.5, fontweight="bold")
        axes[1, 0].set_xlabel("r [nm]", fontsize=7.5)
        axes[1, 0].set_ylabel("φ [rad]", fontsize=7.5)
    else:
        axes[0, 0].text(0.5, 0.5, f"Mod {rec.mode_id}\nf = {rec.frequency_hz*1e-9:.3f} GHz", ha="center", va="center", color=pal.mpl_fg)
        axes[0, 1].text(0.5, 0.5, f"m = {rec.m:+d}, n_r = {rec.n_r}", ha="center", va="center", color=pal.mpl_fg)
        axes[1, 0].text(0.5, 0.5, f"Π_m = {rec.purity:.3f}", ha="center", va="center", color=pal.mpl_fg)

    # (d) Radial profile |c_{m*}(r)| + harmonic bar spectrum w_m
    if rp is not None and rec.harmonic_weights:
        ms = sorted(rec.harmonic_weights.keys())
        ws = [rec.harmonic_weights[k] for k in ms]
        axes[1, 1].bar(ms, ws, color=pal.mpl_accent1, alpha=0.85, width=0.72)
        axes[1, 1].set_ylim(0.0, 1.05)
        axes[1, 1].set_xlabel("m [1]", fontsize=7.5)
        axes[1, 1].set_ylabel("w_m [1]", fontsize=7.5)
        axes[1, 1].set_title(
            f"(d) Widmo wag w_m (Π={rec.purity:.2f}, A_rot={rec.rotary_asymmetry:+.2f})",
            fontsize=8.5,
            fontweight="bold",
        )
    else:
        axes[1, 1].bar([h.m for h in rec.top_harmonics], [h.weight for h in rec.top_harmonics], color=pal.mpl_accent1)
        axes[1, 1].set_title("(d) Wiodące harmoniczne w_m", fontsize=8.5)

    fig.tight_layout()
    return _finalize_png(fig, pal, dpi)


def _render_nonlinear_dynamics_figure(
    *,
    thiele_fit: Any | None,
    bicoherence_result: Any | None,
    frc_result: Any | None,
    parameter_series: TextureParameterSeriesSummary | None,
    pal: _ThemePalette,
    dpi: int,
) -> tuple[bytes, str, int, int]:
    figure_cls, _ = _require_matplotlib()
    fig = figure_cls(figsize=(11.4, 4.3), dpi=dpi, facecolor=pal.mpl_bg)
    ax1, ax2 = fig.subplots(1, 2)
    _style_ax(ax1, pal)
    _style_ax(ax2, pal)

    if thiele_fit is not None:
        res_xy = np.asarray(thiele_fit.residuals_xy, dtype=np.float64)
        idx_t = np.arange(res_xy.shape[0]) * thiele_fit.dt_s * 1e9
        ax1.plot(idx_t, res_xy[:, 0] * 1e12, color=pal.mpl_accent1, lw=1.4, label="Res_x [pN]")
        ax1.plot(idx_t, res_xy[:, 1] * 1e12, color=pal.mpl_accent2, lw=1.4, label="Res_y [pN]")
        ax1.set_xlabel("t [ns]", fontsize=8.5)
        ax1.set_ylabel("Residuum równania Thielego [pN]", fontsize=8.5)
        ax1.set_title(
            f"Thiele ({thiele_fit.fit_regime}, R²={thiele_fit.r_squared:.4f})",
            fontsize=9.5,
            fontweight="bold",
        )
        ax1.legend(fontsize=7.5, facecolor=pal.mpl_panel, labelcolor=pal.mpl_fg)
    elif frc_result is not None:
        f_ghz = frc_result.frequencies_hz * 1e-9
        ax1.plot(f_ghz, frc_result.power_p, color=pal.mpl_accent1, lw=1.8, label="Driven-FRC")
        bb = frc_result.backbone_fit
        p_span = np.linspace(bb.valid_power_range[0], bb.valid_power_range[1], 50)
        f_bb = (bb.omega_0_rad_s + bb.nonlinear_shift_n_rad_s * p_span) / (2.0 * math.pi * 1e9)
        ax1.plot(f_bb, p_span, ls="--", lw=1.5, color=pal.mpl_accent2, label="ω_0 + N·p")
        ax1.set_xlabel("f [GHz]", fontsize=8.5)
        ax1.set_ylabel("Moc bezwymiarowa p [1]", fontsize=8.5)
        ax1.set_title("Driven-FRC i krzywa Slavina–Tiberkevicha", fontsize=9.5, fontweight="bold")
        ax1.legend(fontsize=7.5, facecolor=pal.mpl_panel, labelcolor=pal.mpl_fg)
    elif parameter_series is not None and parameter_series.valid_cases:
        xs = [c.parameter_value_si for c in parameter_series.valid_cases]
        all_keys = sorted(
            {k for c in parameter_series.valid_cases for k in c.tracked_frequencies_hz}
        )[:4]
        for k_br in all_keys:
            ys = [c.tracked_frequencies_hz.get(k_br, float("nan")) * 1e-9 for c in parameter_series.valid_cases]
            ax1.plot(xs, ys, marker="o", lw=1.6, label=k_br)
        ax1.set_xlabel(f"{parameter_series.parameter_name} [{parameter_series.parameter_unit_si}]", fontsize=8.5)
        ax1.set_ylabel("f [GHz]", fontsize=8.5)
        ax1.set_title("Seria parametryczna modów", fontsize=9.5, fontweight="bold")
        if all_keys:
            ax1.legend(fontsize=7.5, facecolor=pal.mpl_panel, labelcolor=pal.mpl_fg)
    else:
        ax1.text(0.5, 0.5, "Brak danych Thiele / FRC w bieżącej sekcji", ha="center", va="center", color=pal.mpl_fg)

    if bicoherence_result is not None:
        f_ghz = bicoherence_result.f_axis_hz * 1e-9
        nf = f_ghz.size
        b2_2d = bicoherence_result.bicoherence_sq.reshape(nf, nf)
        im = ax2.pcolormesh(f_ghz, f_ghz, b2_2d, cmap="inferno", vmin=0.0, vmax=1.0, shading="auto")
        cb = fig.colorbar(im, ax=ax2, fraction=0.046, pad=0.04)
        cb.ax.tick_params(colors=pal.mpl_fg, labelsize=7.5)
        cb.set_label("b²(f₁, f₂) [1]", color=pal.mpl_fg, fontsize=8)
        ax2.set_xlabel("f₁ [GHz]", fontsize=8.5)
        ax2.set_ylabel("f₂ [GHz]", fontsize=8.5)
        ax2.set_title(
            f"Bikoherencja 3MS (N_seg={bicoherence_result.segment_count})",
            fontsize=9.5,
            fontweight="bold",
        )
    elif parameter_series is not None:
        labels = [c.case_id for c in parameter_series.valid_cases]
        q_vals = [c.q_top if c.q_top is not None else math.nan for c in parameter_series.valid_cases]
        ax2.bar(range(len(labels)), q_vals, color=pal.mpl_accent3)
        ax2.set_xticks(range(len(labels)))
        ax2.set_xticklabels(labels, rotation=20, fontsize=7.5)
        ax2.set_ylabel("Q_top [1]", fontsize=8.5)
        ax2.set_title(
            f"Inwariant Q w serii (błędy: {len(parameter_series.failed_cases)})",
            fontsize=9.5,
            fontweight="bold",
        )
    else:
        ax2.text(0.5, 0.5, "Brak mapy bikoherencji 3MS", ha="center", va="center", color=pal.mpl_fg)

    fig.tight_layout()
    return _finalize_png(fig, pal, dpi)


# ── Pure-Stdlib ECMA-376 OOXML Slide & Package Builder ───────────────────────


@dataclass
class _SlideImagePlacement:
    r_id: str
    media_part_name: str
    x_emu: int
    y_emu: int
    cx_emu: int
    cy_emu: int
    provenance: PlotProvenanceRecord


@dataclass
class _SlideTablePlacement:
    x_emu: int
    y_emu: int
    cx_emu: int
    cy_emu: int
    col_widths_emu: list[int]
    rows: list[list[str]]


@dataclass
class _SlideTextBox:
    x_emu: int
    y_emu: int
    cx_emu: int
    cy_emu: int
    paragraphs: list[tuple[str, int, bool, str, bool]]  # (text, pt_x100, bold, hex_color, mono)
    fill_hex: str | None = None
    border_hex: str | None = None


@dataclass
class _SlideSpec:
    section_id: SectionIdLiteral
    title: str
    subtitle: str
    text_boxes: list[_SlideTextBox] = field(default_factory=list)
    tables: list[_SlideTablePlacement] = field(default_factory=list)
    images: list[_SlideImagePlacement] = field(default_factory=list)
    notes_commentary: str = ""
    notes_provenance: dict[str, Any] = field(default_factory=dict)


def _xml_textbox(shape_id: int, name: str, tb: _SlideTextBox) -> str:
    fill_xml = (
        f'<a:solidFill><a:srgbClr val="{tb.fill_hex}"/></a:solidFill>'
        if tb.fill_hex
        else "<a:noFill/>"
    )
    ln_xml = (
        f'<a:ln w="9525"><a:solidFill><a:srgbClr val="{tb.border_hex}"/></a:solidFill></a:ln>'
        if tb.border_hex
        else "<a:ln><a:noFill/></a:ln>"
    )
    paras: list[str] = []
    for text, sz_100, bold, color_hex, is_mono in tb.paragraphs:
        b_attr = ' b="1"' if bold else ' b="0"'
        font_face = "Consolas" if is_mono else "Calibri"
        paras.append(
            f"<a:p>"
            f'<a:r><a:rPr lang="pl-PL" sz="{sz_100}"{b_attr} dirty="0">'
            f'<a:solidFill><a:srgbClr val="{color_hex}"/></a:solidFill>'
            f'<a:latin typeface="{font_face}"/></a:rPr>'
            f"<a:t>{xml_escape(text)}</a:t></a:r>"
            f"</a:p>"
        )
    if not paras:
        paras.append('<a:p><a:endParaRPr lang="pl-PL"/></a:p>')
    return (
        f"<p:sp>"
        f'<p:nvSpPr><p:cNvPr id="{shape_id}" name="{xml_escape(name)}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr>'
        f"<p:spPr>"
        f'<a:xfrm><a:off x="{tb.x_emu}" y="{tb.y_emu}"/><a:ext cx="{tb.cx_emu}" cy="{tb.cy_emu}"/></a:xfrm>'
        f'<a:prstGeom prst="rect"><a:avLst/></a:prstGeom>'
        f"{fill_xml}{ln_xml}"
        f"</p:spPr>"
        f'<p:txBody><a:bodyPr wrap="square" lIns="68580" tIns="45720" rIns="68580" bIns="45720"/><a:lstStyle/>'
        f"{''.join(paras)}"
        f"</p:txBody>"
        f"</p:sp>"
    )


def _xml_table(shape_id: int, tbl: _SlideTablePlacement, pal: _ThemePalette) -> str:
    grid_cols = "".join(f'<a:gridCol w="{w}"/>' for w in tbl.col_widths_emu)
    row_h = max(210_000, tbl.cy_emu // max(1, len(tbl.rows)))
    trs: list[str] = []
    for r_idx, row in enumerate(tbl.rows):
        is_hdr = r_idx == 0
        bg = pal.header_bg_hex if is_hdr else pal.surface_hex
        b_attr = ' b="1"' if is_hdr else ' b="0"'
        sz = 1050 if is_hdr else 950
        tcs: list[str] = []
        for cell_txt in row:
            tcs.append(
                f"<a:tc>"
                f"<a:txBody><a:bodyPr/><a:lstStyle/><a:p>"
                f'<a:r><a:rPr lang="pl-PL" sz="{sz}"{b_attr} dirty="0">'
                f'<a:solidFill><a:srgbClr val="{pal.text_hex}"/></a:solidFill>'
                f'<a:latin typeface="Calibri"/></a:rPr>'
                f"<a:t>{xml_escape(cell_txt)}</a:t></a:r>"
                f"</a:p></a:txBody>"
                f'<a:tcPr marL="45720" marR="45720" marT="22860" marB="22860">'
                f'<a:lnL w="6350"><a:solidFill><a:srgbClr val="{pal.border_hex}"/></a:solidFill></a:lnL>'
                f'<a:lnR w="6350"><a:solidFill><a:srgbClr val="{pal.border_hex}"/></a:solidFill></a:lnR>'
                f'<a:lnT w="6350"><a:solidFill><a:srgbClr val="{pal.border_hex}"/></a:solidFill></a:lnT>'
                f'<a:lnB w="6350"><a:solidFill><a:srgbClr val="{pal.border_hex}"/></a:solidFill></a:lnB>'
                f'<a:solidFill><a:srgbClr val="{bg}"/></a:solidFill>'
                f"</a:tcPr>"
                f"</a:tc>"
            )
        trs.append(f'<a:tr h="{row_h}">{"".join(tcs)}</a:tr>')

    return (
        f"<p:graphicFrame>"
        f'<p:nvGraphicFramePr><p:cNvPr id="{shape_id}" name="Table {shape_id}"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp="1"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr>'
        f'<p:xfrm><a:off x="{tbl.x_emu}" y="{tbl.y_emu}"/><a:ext cx="{tbl.cx_emu}" cy="{tbl.cy_emu}"/></p:xfrm>'
        f'<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table">'
        f"<a:tbl><a:tblPr firstRow=\"1\" bandRow=\"1\"/><a:tblGrid>{grid_cols}</a:tblGrid>{''.join(trs)}</a:tbl>"
        f"</a:graphicData></a:graphic>"
        f"</p:graphicFrame>"
    )


def _xml_picture_with_caption(
    pic_id: int,
    cap_id: int,
    img: _SlideImagePlacement,
    pal: _ThemePalette,
) -> str:
    cap_h = _inch(0.26)
    pic_h = max(_inch(0.5), img.cy_emu - cap_h)
    pic_xml = (
        f"<p:pic>"
        f'<p:nvPicPr><p:cNvPr id="{pic_id}" name="{xml_escape(img.provenance.slot_id)}" descr="{xml_escape(img.provenance.caption)}"/><p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr/></p:nvPicPr>'
        f'<p:blipFill><a:blip r:embed="{img.r_id}"/><a:stretch><a:fillRect/></a:stretch></p:blipFill>'
        f'<p:spPr><a:xfrm><a:off x="{img.x_emu}" y="{img.y_emu}"/><a:ext cx="{img.cx_emu}" cy="{pic_h}"/></a:xfrm>'
        f'<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr>'
        f"</p:pic>"
    )
    badge_color = pal.accent2_hex if img.provenance.kind == "ui_capture" else pal.muted_hex
    cap_box = _SlideTextBox(
        x_emu=img.x_emu,
        y_emu=img.y_emu + pic_h,
        cx_emu=img.cx_emu,
        cy_emu=cap_h,
        paragraphs=[
            (
                f"{img.provenance.caption} · SHA-256: {img.provenance.sha256[:12]}…",
                900,
                img.provenance.kind == "ui_capture",
                badge_color,
                False,
            )
        ],
    )
    return pic_xml + _xml_textbox(cap_id, f"Caption {pic_id}", cap_box)


def _build_slide_xml(slide: _SlideSpec, slide_idx: int, total_slides: int, pal: _ThemePalette) -> str:
    shapes: list[str] = []
    next_id = 2

    # Header title + subtitle + slide counter
    header_tb = _SlideTextBox(
        x_emu=_inch(0.55),
        y_emu=_inch(0.28),
        cx_emu=_inch(12.23),
        cy_emu=_inch(0.85),
        paragraphs=[
            (slide.title, 2200, True, pal.text_hex, False),
            (f"{slide.subtitle}   [{slide_idx}/{total_slides}]", 1100, False, pal.muted_hex, False),
        ],
    )
    shapes.append(_xml_textbox(next_id, "Header", header_tb))
    next_id += 1

    for tb in slide.text_boxes:
        shapes.append(_xml_textbox(next_id, f"TextBox {next_id}", tb))
        next_id += 1

    for tbl in slide.tables:
        shapes.append(_xml_table(next_id, tbl, pal))
        next_id += 1

    for img in slide.images:
        shapes.append(_xml_picture_with_caption(next_id, next_id + 1, img, pal))
        next_id += 2

    return (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
        'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">'
        "<p:cSld>"
        f'<p:bg><p:bgPr><a:solidFill><a:srgbClr val="{pal.bg_hex}"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>'
        "<p:spTree>"
        '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>'
        "<p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>"
        f"{''.join(shapes)}"
        "</p:spTree>"
        "</p:cSld>"
        "<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>"
        "</p:sld>"
    )


def _build_notes_slide_xml(slide: _SlideSpec, slide_idx: int) -> str:
    json_str = json.dumps(slide.notes_provenance, indent=2, ensure_ascii=False, sort_keys=True)
    full_lines = [
        slide.notes_commentary,
        "",
        PROVENANCE_JSON_BEGIN,
        *json_str.splitlines(),
        PROVENANCE_JSON_END,
    ]
    paras = "".join(
        f'<a:p><a:r><a:rPr lang="pl-PL" sz="1000" dirty="0"/><a:t>{xml_escape(line)}</a:t></a:r></a:p>'
        for line in full_lines
    )
    return (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
        '<p:notes xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
        'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
        'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">'
        "<p:cSld><p:spTree>"
        '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>'
        "<p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>"
        "<p:sp>"
        f'<p:nvSpPr><p:cNvPr id="2" name="Notes Placeholder {slide_idx}"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr><p:nvPr><p:ph type="body" idx="1"/></p:nvPr></p:nvSpPr>'
        '<p:spPr><a:xfrm><a:off x="685800" y="1143000"/><a:ext cx="5486400" cy="7315200"/></a:xfrm></p:spPr>'
        f"<p:txBody><a:bodyPr/><a:lstStyle/>{paras}</p:txBody>"
        "</p:sp>"
        "</p:spTree></p:cSld>"
        "<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>"
        "</p:notes>"
    )


def _write_ooxml_package(
    staging_path: Path,
    slides: Sequence[_SlideSpec],
    media_blobs: Mapping[str, bytes],
    pal: _ThemePalette,
    study_title: str,
) -> None:
    created_iso = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    n_slides = len(slides)

    with zipfile.ZipFile(staging_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        # 1. [Content_Types].xml
        ct_overrides = [
            '<Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>',
            '<Override PartName="/ppt/presProps.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presProps+xml"/>',
            '<Override PartName="/ppt/viewProps.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.viewProps+xml"/>',
            '<Override PartName="/ppt/tableStyles.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.tableStyles+xml"/>',
            '<Override PartName="/ppt/slideMasters/slideMaster1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml"/>',
            '<Override PartName="/ppt/slideLayouts/slideLayout1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml"/>',
            '<Override PartName="/ppt/notesMasters/notesMaster1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.notesMaster+xml"/>',
            '<Override PartName="/ppt/theme/theme1.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>',
            '<Override PartName="/ppt/theme/theme2.xml" ContentType="application/vnd.openxmlformats-officedocument.theme+xml"/>',
            '<Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>',
            '<Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/>',
        ]
        for idx in range(1, n_slides + 1):
            ct_overrides.append(
                f'<Override PartName="/ppt/slides/slide{idx}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>'
            )
            ct_overrides.append(
                f'<Override PartName="/ppt/notesSlides/notesSlide{idx}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml"/>'
            )
        zf.writestr(
            "[Content_Types].xml",
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
            '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
            '<Default Extension="xml" ContentType="application/xml"/>'
            '<Default Extension="png" ContentType="image/png"/>'
            f"{''.join(ct_overrides)}"
            "</Types>",
        )

        # 2. _rels/.rels, docProps/core.xml, docProps/app.xml
        zf.writestr(
            "_rels/.rels",
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/>'
            '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/>'
            '<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties" Target="docProps/app.xml"/>'
            "</Relationships>",
        )
        zf.writestr(
            "docProps/core.xml",
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" '
            'xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" '
            'xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">'
            f"<dc:title>{xml_escape(study_title)}</dc:title>"
            "<dc:creator>Fullmag Analyze Studio</dc:creator>"
            f'<dcterms:created xsi:type="dcterms:W3CDTF">{created_iso}</dcterms:created>'
            f'<dcterms:modified xsi:type="dcterms:W3CDTF">{created_iso}</dcterms:modified>'
            "</cp:coreProperties>",
        )
        zf.writestr(
            "docProps/app.xml",
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties">'
            "<Application>Fullmag Scientific OOXML Exporter</Application>"
            "<PresentationFormat>On-screen Show (16:9)</PresentationFormat>"
            f"<Slides>{n_slides}</Slides><Notes>{n_slides}</Notes>"
            "</Properties>",
        )

        # 3. Theme, SlideMaster, SlideLayout, NotesMaster, presProps, viewProps, tableStyles
        # PowerPoint requires a complete style matrix and independent theme
        # parts for the slide and notes masters, even with identical colours.
        fill = '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
        lines = "".join(f'<a:ln w="{width}">{fill}</a:ln>' for width in (9525, 19050, 28575))
        effect = "<a:effectStyle><a:effectLst/></a:effectStyle>"
        theme_xml = (
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="FullmagScientific">'
            "<a:themeElements>"
            '<a:clrScheme name="Fullmag">'
            f'<a:dk1><a:srgbClr val="{pal.text_hex}"/></a:dk1>'
            f'<a:lt1><a:srgbClr val="{pal.bg_hex}"/></a:lt1>'
            f'<a:dk2><a:srgbClr val="{pal.muted_hex}"/></a:dk2>'
            f'<a:lt2><a:srgbClr val="{pal.surface_hex}"/></a:lt2>'
            f'<a:accent1><a:srgbClr val="{pal.accent_hex}"/></a:accent1>'
            f'<a:accent2><a:srgbClr val="{pal.accent2_hex}"/></a:accent2>'
            f'<a:accent3><a:srgbClr val="{pal.good_hex}"/></a:accent3>'
            f'<a:accent4><a:srgbClr val="{pal.warn_hex}"/></a:accent4>'
            f'<a:accent5><a:srgbClr val="{pal.accent_hex}"/></a:accent5>'
            f'<a:accent6><a:srgbClr val="{pal.accent2_hex}"/></a:accent6>'
            f'<a:hlink><a:srgbClr val="{pal.accent_hex}"/></a:hlink>'
            f'<a:folHlink><a:srgbClr val="{pal.accent2_hex}"/></a:folHlink>'
            "</a:clrScheme>"
            '<a:fontScheme name="FullmagFonts">'
            '<a:majorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont>'
            '<a:minorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/></a:minorFont>'
            "</a:fontScheme>"
            '<a:fmtScheme name="FullmagFmt">'
            f"<a:fillStyleLst>{fill * 3}</a:fillStyleLst>"
            f"<a:lnStyleLst>{lines}</a:lnStyleLst>"
            f"<a:effectStyleLst>{effect * 3}</a:effectStyleLst>"
            f"<a:bgFillStyleLst>{fill * 3}</a:bgFillStyleLst>"
            "</a:fmtScheme>"
            "</a:themeElements>"
            "</a:theme>"
        )
        zf.writestr("ppt/theme/theme1.xml", theme_xml)
        zf.writestr("ppt/theme/theme2.xml", theme_xml)

        zf.writestr(
            "ppt/slideMasters/slideMaster1.xml",
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<p:sldMaster xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
            'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
            'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">'
            '<p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>'
            '<p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>'
            "</p:spTree></p:cSld>"
            '<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>'
            '<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst>'
            "</p:sldMaster>",
        )
        zf.writestr(
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>'
            '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="../theme/theme1.xml"/>'
            "</Relationships>",
        )
        zf.writestr(
            "ppt/slideLayouts/slideLayout1.xml",
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<p:sldLayout xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
            'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
            'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" type="blank" preserve="1">'
            '<p:cSld name="Blank"><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>'
            '<p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>'
            "</p:spTree></p:cSld>"
            "<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>"
            "</p:sldLayout>",
        )
        zf.writestr(
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="../slideMasters/slideMaster1.xml"/>'
            "</Relationships>",
        )
        zf.writestr(
            "ppt/notesMasters/notesMaster1.xml",
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<p:notesMaster xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
            'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
            'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">'
            '<p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>'
            '<p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>'
            "</p:spTree></p:cSld>"
            '<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>'
            "</p:notesMaster>",
        )
        zf.writestr(
            "ppt/notesMasters/_rels/notesMaster1.xml.rels",
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="../theme/theme2.xml"/>'
            "</Relationships>",
        )
        zf.writestr(
            "ppt/presProps.xml",
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<p:presentationPr xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
            'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
            'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"/>',
        )
        zf.writestr(
            "ppt/viewProps.xml",
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<p:viewPr xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
            'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
            'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"/>',
        )
        zf.writestr(
            "ppt/tableStyles.xml",
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<a:tblStyleLst xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" def="{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}"/>',
        )

        # 4. Presentation root & relationships
        pres_rels = [
            '<Relationship Id="rIdMaster1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster" Target="slideMasters/slideMaster1.xml"/>',
            '<Relationship Id="rIdNotesMaster1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesMaster" Target="notesMasters/notesMaster1.xml"/>',
            '<Relationship Id="rIdPresProps" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/presProps" Target="presProps.xml"/>',
            '<Relationship Id="rIdViewProps" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/viewProps" Target="viewProps.xml"/>',
            '<Relationship Id="rIdTheme1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme" Target="theme/theme1.xml"/>',
            '<Relationship Id="rIdTableStyles" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/tableStyles" Target="tableStyles.xml"/>',
        ]
        sld_ids: list[str] = []
        for idx in range(1, n_slides + 1):
            rid = f"rIdSlide{idx}"
            pres_rels.append(
                f'<Relationship Id="{rid}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide{idx}.xml"/>'
            )
            sld_ids.append(f'<p:sldId id="{255 + idx}" r:id="{rid}"/>')

        zf.writestr(
            "ppt/_rels/presentation.xml.rels",
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            f"{''.join(pres_rels)}"
            "</Relationships>",
        )
        zf.writestr(
            "ppt/presentation.xml",
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<p:presentation xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
            'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
            'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" saveSubsetFonts="1">'
            '<p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rIdMaster1"/></p:sldMasterIdLst>'
            '<p:notesMasterIdLst><p:notesMasterId r:id="rIdNotesMaster1"/></p:notesMasterIdLst>'
            f"<p:sldIdLst>{''.join(sld_ids)}</p:sldIdLst>"
            f'<p:sldSz cx="{SLIDE_WIDTH_EMU}" cy="{SLIDE_HEIGHT_EMU}" type="screen16x9"/>'
            f'<p:notesSz cx="{NOTES_WIDTH_EMU}" cy="{NOTES_HEIGHT_EMU}"/>'
            "</p:presentation>",
        )

        # 5. Slides, Slide Rels, NotesSlides, NotesSlide Rels, and Media PNGs
        for idx, slide in enumerate(slides, start=1):
            zf.writestr(
                f"ppt/slides/slide{idx}.xml",
                _build_slide_xml(slide, idx, n_slides, pal),
            )
            s_rels = [
                '<Relationship Id="rIdLayout1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout" Target="../slideLayouts/slideLayout1.xml"/>',
                f'<Relationship Id="rIdNotes1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide{idx}.xml"/>',
            ]
            for img in slide.images:
                s_rels.append(
                    f'<Relationship Id="{img.r_id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/{img.media_part_name}"/>'
                )
            zf.writestr(
                f"ppt/slides/_rels/slide{idx}.xml.rels",
                '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                f"{''.join(s_rels)}"
                "</Relationships>",
            )
            zf.writestr(
                f"ppt/notesSlides/notesSlide{idx}.xml",
                _build_notes_slide_xml(slide, idx),
            )
            zf.writestr(
                f"ppt/notesSlides/_rels/notesSlide{idx}.xml.rels",
                '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                '<Relationship Id="rIdNotesMaster" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesMaster" Target="../notesMasters/notesMaster1.xml"/>'
                f'<Relationship Id="rIdSlide" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="../slides/slide{idx}.xml"/>'
                "</Relationships>",
            )

        for media_name, png_bytes in media_blobs.items():
            zf.writestr(f"ppt/media/{media_name}", png_bytes)


# ── Post-Write OOXML / PNG / Provenance Integrity Verifier ───────────────────


def extract_notes_provenance_json(notes_text: str) -> dict[str, Any]:
    """Extract and parse the structured JSON provenance block from presenter notes text."""
    i0 = notes_text.find(PROVENANCE_JSON_BEGIN)
    i1 = notes_text.find(PROVENANCE_JSON_END)
    if i0 < 0 or i1 < 0 or i1 <= i0:
        raise ValueError("Presenter notes missing PROVENANCE JSON block markers")
    raw_json = notes_text[i0 + len(PROVENANCE_JSON_BEGIN) : i1].strip()
    parsed = json.loads(raw_json)
    if not isinstance(parsed, dict):
        raise ValueError("Presenter notes provenance payload must be a JSON object")
    return parsed


def _verify_master_themes(zf: zipfile.ZipFile, ns: dict[str, str]) -> None:
    """Check the slide and presenter notes themes in a Fullmag report."""
    content_types = ET.fromstring(zf.read("[Content_Types].xml"))
    theme_parts = {
        item.get("PartName", "").lstrip("/")
        for item in content_types
        if item.get("ContentType") == "application/vnd.openxmlformats-officedocument.theme+xml"
    }
    seen: set[str] = set()
    for name in ("slideMaster", "notesMaster"):
        folder = f"ppt/{name}s"
        rel_name = f"{folder}/_rels/{name}1.xml.rels"
        if rel_name not in zf.namelist():
            raise ValueError(f"Missing relationships for {name}")
        rels = ET.fromstring(zf.read(rel_name))
        targets = [
            el.attrib.get("Target", "")
            for el in rels.findall("rel:Relationship", ns)
            if el.get("Type") == ns["r"] + "/theme" and el.get("TargetMode") != "External"
        ]
        if len(targets) != 1:
            raise ValueError(f"Expected one internal theme for {name}")
        part = posixpath.normpath(posixpath.join(folder, targets[0])).lstrip("/")
        if part in seen:
            raise ValueError("Slide and notes masters must have separate theme parts")
        if part not in theme_parts or part not in zf.namelist():
            raise ValueError(f"Missing or unregistered theme part for {name}")
        seen.add(part)
        theme = ET.fromstring(zf.read(part))
        for kind in ("fillStyleLst", "lnStyleLst", "effectStyleLst", "bgFillStyleLst"):
            entries = theme.find(f"a:themeElements/a:fmtScheme/a:{kind}", ns)
            if entries is None or len(entries) < 3:
                raise ValueError(f"Incomplete theme style matrix in {part} ({kind})")


def verify_pptx_integrity(
    pptx_path: str | Path,
    *,
    expected_slides: int | None = None,
    expected_image_sha256: Mapping[str, str] | None = None,
) -> PptxIntegrityAuditResult:
    """Verify ZIP CRCs, XML well-formedness, 16:9 sldSz, image rels, PNG headers/readability, and presenter notes JSON."""
    p = Path(pptx_path)
    if not p.is_file() or not zipfile.is_zipfile(p):
        raise ValueError(f"{str(p)!r} is not a valid OOXML ZIP file")

    raw_file_bytes = p.read_bytes()
    file_sha = hashlib.sha256(raw_file_bytes).hexdigest()

    ns = {
        "p": "http://schemas.openxmlformats.org/presentationml/2006/main",
        "a": "http://schemas.openxmlformats.org/drawingml/2006/main",
        "r": "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        "rel": "http://schemas.openxmlformats.org/package/2006/relationships",
    }

    with zipfile.ZipFile(p, "r") as zf:
        bad_member = zf.testzip()
        if bad_member is not None:
            raise ValueError(f"Corrupted ZIP CRC on member {bad_member!r}")

        namelist = set(zf.namelist())
        for req in ("[Content_Types].xml", "_rels/.rels", "ppt/presentation.xml"):
            if req not in namelist:
                raise ValueError(f"Missing required OOXML entry {req!r}")
            ET.fromstring(zf.read(req))

        _verify_master_themes(zf, ns)
        pres = ET.fromstring(zf.read("ppt/presentation.xml"))
        sz = pres.find("p:sldSz", ns)
        if sz is None or int(sz.attrib.get("cx", "0")) != SLIDE_WIDTH_EMU or int(
            sz.attrib.get("cy", "0")
        ) != SLIDE_HEIGHT_EMU:
            raise ValueError("Presentation slide size does not match 16:9 (12192000 x 6858000 EMU)")

        sld_ids = pres.findall("p:sldIdLst/p:sldId", ns)
        slide_count = len(sld_ids)
        if slide_count < 1:
            raise ValueError("Presentation contains zero slides")
        if expected_slides is not None and slide_count != expected_slides:
            raise ValueError(
                f"Expected {expected_slides} slides, found {slide_count}"
            )

        notes_count = 0
        referenced_media: set[str] = set()
        for idx in range(1, slide_count + 1):
            s_part = f"ppt/slides/slide{idx}.xml"
            sr_part = f"ppt/slides/_rels/slide{idx}.xml.rels"
            n_part = f"ppt/notesSlides/notesSlide{idx}.xml"
            if s_part not in namelist or sr_part not in namelist or n_part not in namelist:
                raise ValueError(f"Slide {idx} missing slide/rels/notes part")

            s_xml = ET.fromstring(zf.read(s_part))
            sr_xml = ET.fromstring(zf.read(sr_part))
            n_xml = ET.fromstring(zf.read(n_part))
            notes_count += 1

            rel_targets: dict[str, str] = {}
            for rel_el in sr_xml.findall("rel:Relationship", ns):
                rid = rel_el.attrib["Id"]
                target = rel_el.attrib["Target"]
                resolved_target = os.path.normpath(os.path.join("ppt/slides", target)).replace("\\", "/")
                if resolved_target not in namelist:
                    raise ValueError(
                        f"Dangling relationship {rid!r} -> {resolved_target!r} in {sr_part}"
                    )
                rel_targets[rid] = resolved_target

            for blip in s_xml.findall(".//a:blip", ns):
                embed_id = blip.attrib.get(f"{{{ns['r']}}}embed")
                if not embed_id or embed_id not in rel_targets:
                    raise ValueError(f"Slide {idx} references missing image relationship {embed_id!r}")
                referenced_media.add(rel_targets[embed_id])

            notes_text = "\n".join(t.text or "" for t in n_xml.findall(".//a:t", ns))
            prov = extract_notes_provenance_json(notes_text)
            if "python_script" not in prov or "plot_provenance" not in prov:
                raise ValueError(f"Slide {idx} presenter notes missing required provenance keys")

        media_parts = sorted(m for m in namelist if m.startswith("ppt/media/"))
        img_shas: dict[str, str] = {}
        for m_part in media_parts:
            blob = zf.read(m_part)
            if not blob.startswith(PNG_SIGNATURE):
                raise ValueError(f"Embedded media {m_part!r} lacks PNG signature")
            sha = hashlib.sha256(blob).hexdigest()
            img_shas[m_part] = sha
            image_mod = _require_pil_image()
            with image_mod.open(io.BytesIO(blob)) as im:
                w, h = im.size
                arr = np.asarray(im.convert("RGB"), dtype=np.float64)
            if w < 16 or h < 16:
                raise ValueError(f"Embedded PNG {m_part!r} has invalid dimensions {w}x{h}")
            # Readability check: chart/render must not be a completely uniform blank canvas
            if float(np.std(arr)) < 0.5:
                raise ValueError(f"Embedded PNG {m_part!r} failed non-blank readability check")

        if expected_image_sha256 is not None:
            for part_key, exp_sha in expected_image_sha256.items():
                full_key = part_key if part_key.startswith("ppt/media/") else f"ppt/media/{part_key}"
                if img_shas.get(full_key) != exp_sha:
                    raise ValueError(
                        f"Embedded PNG {full_key!r} SHA-256 mismatch: expected {exp_sha}, got {img_shas.get(full_key)}"
                    )

    return PptxIntegrityAuditResult(
        verified_zip_integrity=True,
        slide_count=slide_count,
        notes_count=notes_count,
        embedded_image_count=len(img_shas),
        sha256=file_sha,
        size_bytes=len(raw_file_bytes),
        image_sha256_by_part=img_shas,
    )


# ── Main Public Presentation Exporter ─────────────────────────────────────────


def export_topological_excitation_pptx(
    *,
    output_path: str | Path,
    mode_result: Any,
    equilibrium_m0: NDArray[np.floating] | None = None,
    x_coords_m: NDArray[np.floating] | None = None,
    y_coords_m: NDArray[np.floating] | None = None,
    active_mask: NDArray[np.bool_] | None = None,
    circular_dichroism: Any | None = None,
    thiele_fit: Any | None = None,
    bicoherence_result: Any | None = None,
    frc_result: Any | None = None,
    parameter_series: TextureParameterSeriesSummary | None = None,
    modal_diagnostics_by_id: Mapping[str, Any] | None = None,
    deep_dive_mode_ids: Sequence[str] | None = None,
    ui_capture_attachments: Sequence[UiCaptureAttachment] = (),
    study_metadata: Mapping[str, Any] | None = None,
    config: PptxReportConfig | None = None,
    theme: PptxThemeLiteral | None = None,
    allowed_root: str | Path | None = None,
) -> TopologicalPptxExportReceipt:
    """Generate and atomically verify a 7-section 16:9 OOXML ``.pptx`` scientific report."""
    cfg = config if config is not None else PptxReportConfig()
    if theme is not None:
        cfg = replace(cfg, theme=theme)
    if mode_result is None or getattr(mode_result, "schema_version", None) != "topological_modes.v1" or not getattr(
        mode_result, "modes", None
    ):
        raise ValueError(
            "mode_result must be a complete 'topological_modes.v1' classification result with >= 1 mode"
        )

    final_path = _validate_safe_output_path(
        output_path, overwrite=cfg.overwrite, allowed_root=allowed_root
    )
    if cfg.template_pptx_path is not None:
        _validate_optional_template_16x9(
            cfg.template_pptx_path, allowed_root=allowed_root
        )

    pal = _THEMES[cfg.theme]
    meta = dict(study_metadata) if study_metadata is not None else {}
    study_name = str(meta.get("study_name") or "topological_spin_texture_study")
    run_id = str(meta.get("run_id") or "standalone-offline")
    stage_id = str(meta.get("stage_id") or "postprocess")
    dataset_rev = str(meta.get("dataset_revision") or "rev-1")
    commit_sha = str(meta.get("commit_sha") or "untracked-local")
    req_exec = dict(
        meta.get("requested_execution")
        or mode_result.provenance.get("requested_config", {"device": "auto"})
    )
    res_exec = dict(
        meta.get("resolved_execution")
        or mode_result.provenance.get("resolved_execution", {"device": "cpu"})
    )
    repro_script = str(
        meta.get("python_script")
        or (
            "import fullmag as fm\n"
            "from fullmag.analysis.topological_modes import classify_topological_modes\n"
            "from fullmag.analysis.pptx_report import export_topological_excitation_pptx\n"
            f"# run_id={run_id!r}, stage_id={stage_id!r}, cache_key={mode_result.cache_key!r}\n"
            f"export_topological_excitation_pptx(output_path={final_path.name!r}, mode_result=result, theme={cfg.theme!r})"
        )
    )

    media_blobs: dict[str, bytes] = {}
    expected_shas: dict[str, str] = {}
    prov_counts = {"data_render": 0, "ui_capture": 0}
    media_counter = 0

    def _register_image(
        slot_id: str,
        kind: PlotProvenanceKindLiteral,
        raw_png: bytes,
        sha: str,
        w_px: int,
        h_px: int,
        detail_label: str,
    ) -> tuple[str, PlotProvenanceRecord]:
        nonlocal media_counter
        media_counter += 1
        part_name = f"image{media_counter}.png"
        base_cap = CAPTION_DATA_RENDER if kind == "data_render" else CAPTION_UI_CAPTURE
        caption = f"{detail_label} — {base_cap}"
        rec = PlotProvenanceRecord(
            slot_id=slot_id,
            media_name=part_name,
            kind=kind,
            caption=caption,
            sha256=sha,
            width_px=w_px,
            height_px=h_px,
        )
        media_blobs[part_name] = raw_png
        expected_shas[part_name] = sha
        prov_counts[kind] += 1
        return part_name, rec

    # Pre-verify all optional ui_capture attachments fail-closed BEFORE building slides
    ui_by_mode: dict[str, list[tuple[UiCaptureAttachment, bytes, str, int, int]]] = {}
    for att in ui_capture_attachments:
        raw_u, sha_u, wu, hu = att.resolve_verified_bytes()
        key_m = att.target_mode_id or "__deck__"
        ui_by_mode.setdefault(key_m, []).append((att, raw_u, sha_u, wu, hu))

    def _make_notes_prov(
        section_id: SectionIdLiteral,
        slide_plots: Sequence[PlotProvenanceRecord],
    ) -> dict[str, Any]:
        return {
            "schema_version": "fullmag.pptx_slide_provenance.v1",
            "section_id": section_id,
            "run_id": run_id,
            "stage_id": stage_id,
            "dataset_revision": dataset_rev,
            "commit_sha": commit_sha,
            "source_sha256": mode_result.cache_key,
            "execution": {
                "requested": req_exec,
                "resolved": res_exec,
            },
            "plot_provenance": [
                {
                    "slot_id": p.slot_id,
                    "media_name": p.media_name,
                    "kind": p.kind,
                    "caption": p.caption,
                    "sha256": p.sha256,
                    "width_px": p.width_px,
                    "height_px": p.height_px,
                }
                for p in slide_plots
            ],
            "python_script": repro_script,
        }

    slides: list[_SlideSpec] = []
    omitted_sections: dict[str, str] = {}
    inv = mode_result.texture_invariants

    # ── Section 1: Title & Provenance ──
    if "title_provenance" in cfg.include_sections:
        mat = meta.get("material") or {}
        mat_summary = ", ".join(f"{k}={v}" for k, v in mat.items()) if isinstance(mat, Mapping) and mat else "Wg artefaktu źródłowego"
        tbl_prov = _SlideTablePlacement(
            x_emu=_inch(0.55),
            y_emu=_inch(1.45),
            cx_emu=_inch(12.23),
            cy_emu=_inch(4.80),
            col_widths_emu=[_inch(3.20), _inch(9.03)],
            rows=[
                ["Pole kontraktu / Provenance", "Wartość zweryfikowana"],
                ["Nazwa badania (Study)", study_name],
                ["Klasa tekstury równowagi", f"{inv.texture_class}  (Q = {inv.Q:+.4f}, trust = {inv.trust})"],
                ["Identyfikator biegu / etapu", f"run_id={run_id} · stage_id={stage_id} · rev={dataset_rev}"],
                ["Parametry materiałowe (SI)", mat_summary],
                ["Dyskretyzacja i konwencja fazy", f"{mode_result.discretization.upper()} · {mode_result.phasor_convention}"],
                ["Requested execution (intencja)", json.dumps(req_exec, sort_keys=True)],
                ["Resolved execution (wykonanie)", json.dumps(res_exec, sort_keys=True)],
                ["Commit SHA / Cache SHA-256", f"{commit_sha[:16]} · {mode_result.cache_key[:24]}…"],
            ],
        )
        slides.append(
            _SlideSpec(
                section_id="title_provenance",
                title=f"Spektroskopia wzbudzeń topologicznych · {study_name}",
                subtitle="Sekcja 1 · Strona tytułowa, konfiguracja fizyczna i provenance wykonania",
                tables=[tbl_prov],
                notes_commentary=(
                    f"Slajd tytułowy badania {study_name}. Zachowuje pełne rozdzielenie "
                    "intencji użytkownika (requested_execution) od faktycznego wykonania (resolved_execution)."
                ),
                notes_provenance=_make_notes_prov("title_provenance", ()),
            )
        )

    # ── Section 2: Equilibrium State & Topology ──
    if "equilibrium_topology" in cfg.include_sections:
        eq_png, eq_sha, eq_w, eq_h = _render_equilibrium_figure(
            equilibrium_m0, x_coords_m, y_coords_m, active_mask, inv, pal, cfg.dpi
        )
        eq_part, eq_prov = _register_image(
            "equilibrium_m0_and_radial",
            "data_render",
            eq_png,
            eq_sha,
            eq_w,
            eq_h,
            "Pole równowagi m_0 i profil rdzenia",
        )
        eq_img = _SlideImagePlacement(
            r_id="rIdImg1",
            media_part_name=eq_part,
            x_emu=_inch(0.55),
            y_emu=_inch(1.35),
            cx_emu=_inch(7.35),
            cy_emu=_inch(5.55),
            provenance=eq_prov,
        )
        e_core_str = (
            f"{inv.core_local_energy_j * 1e18:.4f} aJ"
            if inv.core_local_energy_j is not None
            else "null (brak gęstości energii)"
        )
        eq_tbl = _SlideTablePlacement(
            x_emu=_inch(8.10),
            y_emu=_inch(1.35),
            cx_emu=_inch(4.68),
            cy_emu=_inch(5.20),
            col_widths_emu=[_inch(2.28), _inch(2.40)],
            rows=[
                ["Inwariant", "Wartość SI"],
                ["Klasa tekstury", inv.texture_class],
                ["Ładunek Q (0940)", f"{inv.Q:+.5f} ({inv.trust})"],
                ["Polaryzacja rdzenia P", f"{inv.P:+d}"],
                ["Cyrkulacja C", f"{inv.C:+d}"],
                ["Wirowość W", f"{inv.W:+d}"],
                ["Helikalność γ_hel", f"{inv.helicity_rad:+.4f} rad"],
                ["Środek R_0 (X_0, Y_0)", f"({inv.center_xy_m[0]*1e9:.2f}, {inv.center_xy_m[1]*1e9:.2f}) nm"],
                ["Promień rdzenia r_core", f"{inv.core_radius_m*1e9:.2f} nm"],
                ["Energia rdzenia E_core", e_core_str],
            ],
        )
        slides.append(
            _SlideSpec(
                section_id="equilibrium_topology",
                title="Stan równowagi i inwarianty topologiczne",
                subtitle="Sekcja 2 · Rozkład magnetyzacji m_0(r) i kwalifikacja ładunku Berga–Lüschera",
                tables=[eq_tbl],
                images=[eq_img],
                notes_commentary=(
                    f"Inwarianty topologiczne stanu odniesienia: Q={inv.Q:+.5f} ({inv.trust}), "
                    f"P={inv.P:+d}, C={inv.C:+d}, W={inv.W:+d}, klasa={inv.texture_class}."
                ),
                notes_provenance=_make_notes_prov("equilibrium_topology", [eq_prov]),
            )
        )

    # ── Section 3: Excitation Spectrum & Multiplets ──
    if "spectrum_multiplets" in cfg.include_sections:
        sp_png, sp_sha, sp_w, sp_h = _render_spectrum_and_multiplets_figure(
            mode_result, circular_dichroism, pal, cfg.dpi
        )
        sp_part, sp_prov = _register_image(
            "spectrum_and_multiplets",
            "data_render",
            sp_png,
            sp_sha,
            sp_w,
            sp_h,
            "Widmo wzbudzeń i multiplety f(n_r, m)",
        )
        sp_img = _SlideImagePlacement(
            r_id="rIdImg1",
            media_part_name=sp_part,
            x_emu=_inch(0.55),
            y_emu=_inch(1.30),
            cx_emu=_inch(12.23),
            cy_emu=_inch(5.65),
            provenance=sp_prov,
        )
        slides.append(
            _SlideSpec(
                section_id="spectrum_multiplets",
                title="Widmo wzbudzeń, dychroizm kołowy i multiplety f(n_r, m)",
                subtitle="Sekcja 3 · Reguły wyboru RF i rozszczepienie żyroskopowe dubletów ±|m|",
                images=[sp_img],
                notes_commentary=(
                    f"Zestawienie widma odpowiedzi oraz dyspersji azymutalnej f(n_r, m). "
                    f"Liczba wykrytych dubletów żyroskopowych: {len(mode_result.doublets)}."
                ),
                notes_provenance=_make_notes_prov("spectrum_multiplets", [sp_prov]),
            )
        )

    # ── Section 4: Paginated Mode Classification Table (<= 14 rows / slide!) ──
    if "mode_table" in cfg.include_sections:
        all_modes = list(mode_result.modes)
        n_pages = max(1, math.ceil(len(all_modes) / MAX_MODE_ROWS_PER_SLIDE))
        diag_map = modal_diagnostics_by_id or {}
        for page_idx in range(n_pages):
            chunk = all_modes[
                page_idx * MAX_MODE_ROWS_PER_SLIDE : (page_idx + 1) * MAX_MODE_ROWS_PER_SLIDE
            ]
            rows = [
                [
                    "Mod",
                    "f [GHz]",
                    "n_r",
                    "m",
                    "n_z",
                    "Rotacja",
                    "Π_m",
                    "A_rot",
                    "η_core",
                    "E_ν / Q_fac",
                    "Status",
                ]
            ]
            for m_rec in chunk:
                d_info = diag_map.get(m_rec.mode_id)
                if d_info is not None and getattr(d_info, "Q_factor", None) is not None:
                    eq_str = f"{d_info.ellipticity_factor:.2f} / {d_info.Q_factor:.0f}"
                else:
                    eq_str = "—"
                rows.append(
                    [
                        str(m_rec.mode_id),
                        f"{m_rec.frequency_hz * 1e-9:.4f}",
                        str(m_rec.n_r),
                        f"{m_rec.m:+d}",
                        ("null" if m_rec.n_z is None else str(m_rec.n_z)),
                        str(m_rec.rotary_sense),
                        f"{m_rec.purity:.3f}",
                        f"{m_rec.rotary_asymmetry:+.3f}",
                        f"{m_rec.core_localization_eta:.3f}",
                        eq_str,
                        str(m_rec.classification_status),
                    ]
                )
            col_w = [
                _inch(1.15),
                _inch(1.15),
                _inch(0.65),
                _inch(0.65),
                _inch(0.70),
                _inch(1.10),
                _inch(0.95),
                _inch(0.95),
                _inch(0.95),
                _inch(1.48),
                _inch(2.50),
            ]
            tbl_m = _SlideTablePlacement(
                x_emu=_inch(0.55),
                y_emu=_inch(1.30),
                cx_emu=sum(col_w),
                cy_emu=_inch(5.55),
                col_widths_emu=col_w,
                rows=rows,
            )
            slides.append(
                _SlideSpec(
                    section_id="mode_table",
                    title=f"Tabela klasyfikacji modów ({page_idx + 1}/{n_pages})",
                    subtitle=f"Sekcja 4 · Paginacja ≤ {MAX_MODE_ROWS_PER_SLIDE} wierszy na slajd (konwencja {mode_result.phasor_convention})",
                    tables=[tbl_m],
                    notes_commentary=(
                        f"Strona {page_idx + 1}/{n_pages} tabeli klasyfikacji cylindrycznej (n_r, m, n_z). "
                        "Mody poniżej progu czystości są jawnie oznaczone jako hybrid_unclassified."
                    ),
                    notes_provenance=_make_notes_prov("mode_table", ()),
                )
            )

    # ── Section 5: Deep-Dive 2x2 Mode Cards (+ optional ui_capture) ──
    if "deep_dive_cards" in cfg.include_sections:
        by_id = {m.mode_id: m for m in mode_result.modes}
        if deep_dive_mode_ids is not None:
            selected_modes = [by_id[mid] for mid in deep_dive_mode_ids if mid in by_id]
        else:
            selected_modes = list(mode_result.modes[: min(3, len(mode_result.modes))])

        for m_rec in selected_modes:
            att_list = ui_by_mode.get(m_rec.mode_id, [])
            has_ui = len(att_list) > 0
            dd_png, dd_sha, dd_w, dd_h = _render_mode_deep_dive_2x2_figure(
                m_rec, pal, cfg.dpi, compact_width=has_ui
            )
            dd_part, dd_prov = _register_image(
                f"deep_dive_{m_rec.mode_id}",
                "data_render",
                dd_png,
                dd_sha,
                dd_w,
                dd_h,
                f"Karta 2×2 modu {m_rec.mode_id}",
            )
            slide_imgs: list[_SlideImagePlacement] = []
            slide_provs: list[PlotProvenanceRecord] = [dd_prov]

            if has_ui:
                slide_imgs.append(
                    _SlideImagePlacement(
                        r_id="rIdImg1",
                        media_part_name=dd_part,
                        x_emu=_inch(0.55),
                        y_emu=_inch(1.30),
                        cx_emu=_inch(7.65),
                        cy_emu=_inch(5.60),
                        provenance=dd_prov,
                    )
                )
                att, raw_u, sha_u, wu, hu = att_list[0]
                u_part, u_prov = _register_image(
                    att.slot_id, "ui_capture", raw_u, sha_u, wu, hu, att.label
                )
                slide_provs.append(u_prov)
                slide_imgs.append(
                    _SlideImagePlacement(
                        r_id="rIdImg2",
                        media_part_name=u_part,
                        x_emu=_inch(8.40),
                        y_emu=_inch(1.30),
                        cx_emu=_inch(4.38),
                        cy_emu=_inch(5.60),
                        provenance=u_prov,
                    )
                )
            else:
                slide_imgs.append(
                    _SlideImagePlacement(
                        r_id="rIdImg1",
                        media_part_name=dd_part,
                        x_emu=_inch(0.55),
                        y_emu=_inch(1.30),
                        cx_emu=_inch(12.23),
                        cy_emu=_inch(5.60),
                        provenance=dd_prov,
                    )
                )

            slides.append(
                _SlideSpec(
                    section_id="deep_dive_cards",
                    title=f"Analiza szczegółowa modu {m_rec.mode_id} · f = {m_rec.frequency_hz*1e-9:.4f} GHz",
                    subtitle=(
                        f"Sekcja 5 · (n_r={m_rec.n_r}, m={m_rec.m:+d}, rotacja={m_rec.rotary_sense}, "
                        f"Π_m={m_rec.purity:.3f}, status={m_rec.classification_status})"
                    ),
                    images=slide_imgs,
                    notes_commentary=(
                        f"Karta 2x2 modu {m_rec.mode_id}: amplituda, faza twilight, rozwinięcie (r, phi) "
                        "oraz widmo wag harmonicznych. Zachowano ścisłe rozróżnienie data_render vs ui_capture."
                    ),
                    notes_provenance=_make_notes_prov("deep_dive_cards", slide_provs),
                )
            )

    # ── Section 6: Optional Nonlinear Dynamics, Thiele, Series & 3MS ──
    if "nonlinear_dynamics" in cfg.include_sections:
        has_nl = any(
            x is not None
            for x in (thiele_fit, bicoherence_result, frc_result, parameter_series)
        )
        if not has_nl:
            omitted_sections["nonlinear_dynamics"] = (
                "Pominięto opcjonalną sekcję dynamiki nieliniowej (brak danych Thiele, Driven-FRC, 3MS i serii)."
            )
        else:
            nl_png, nl_sha, nl_w, nl_h = _render_nonlinear_dynamics_figure(
                thiele_fit=thiele_fit,
                bicoherence_result=bicoherence_result,
                frc_result=frc_result,
                parameter_series=parameter_series,
                pal=pal,
                dpi=cfg.dpi,
            )
            nl_part, nl_prov = _register_image(
                "nonlinear_thiele_3ms",
                "data_render",
                nl_png,
                nl_sha,
                nl_w,
                nl_h,
                "Dynamika Thielego, Driven-FRC / seria i bikoherencja 3MS",
            )
            nl_img = _SlideImagePlacement(
                r_id="rIdImg1",
                media_part_name=nl_part,
                x_emu=_inch(0.55),
                y_emu=_inch(1.30),
                cx_emu=_inch(12.23),
                cy_emu=_inch(5.60),
                provenance=nl_prov,
            )
            slides.append(
                _SlideSpec(
                    section_id="nonlinear_dynamics",
                    title="Dynamika rdzenia, równanie Thielego, serie i rozpad 3MS",
                    subtitle="Sekcja 6 · Reżim nieliniowy, identyfikowalność parametrów i blokada fazowa trójmagnonowa",
                    images=[nl_img],
                    notes_commentary=(
                        "Zestawienie analizy nieliniowej / transportowej: odwrotne dopasowanie Thielego, "
                        "odpowiedź Driven-FRC / seria parametryczna oraz bikoherencja trójmagnonowa b^2(f1, f2)."
                    ),
                    notes_provenance=_make_notes_prov("nonlinear_dynamics", [nl_prov]),
                )
            )

    # ── Section 7: Limitations, Scope of Validity & DOI Bibliography ──
    if "limitations_bibliography" in cfg.include_sections:
        lim_box = _SlideTextBox(
            x_emu=_inch(0.55),
            y_emu=_inch(1.30),
            cx_emu=_inch(5.65),
            cy_emu=_inch(5.55),
            fill_hex=pal.surface_hex,
            border_hex=pal.border_hex,
            paragraphs=[
                ("Zakres ważności i oznaczenia kwalifikacji", 1300, True, pal.text_hex, False),
                ("• ANALYTIC MODEL: granica żyroskopowa f_G0 = κ / (2π|G_z|) oraz krzywa Slavina–Tiberkevicha ω_0 + N·p.", 950, False, pal.text_hex, False),
                ("• APPROXIMATE: lokalny promień rdzenia i estymator bikoherencji Welcha przy skończonej liczbie segmentów.", 950, False, pal.text_hex, False),
                ("• NOT VERIFIED: ścieżki sprzętowe i reżimy nieuruchomione w bieżącym artefakcie źródłowym.", 950, False, pal.warn_hex if cfg.theme == "presentation_dark" else pal.text_hex, False),
                (f"• Parametry siatki biegunowej: M_max={mode_result.provenance['requested_config']['m_max']}, N_r={mode_result.provenance['requested_config']['n_r']}, N_φ={mode_result.provenance['requested_config']['n_phi']}.", 950, False, pal.muted_hex, False),
                (f"• Próg czystości Π_min={mode_result.provenance['requested_config']['purity_threshold']:.2f}; jitter czasu ≤ 1e-6·Δt_s.", 950, False, pal.muted_hex, False),
            ],
        )
        bib_paras: list[tuple[str, int, bool, str, bool]] = [
            ("Bibliografia naukowa (1080 §12 — DOI)", 1300, True, pal.text_hex, False)
        ]
        for ref in PRIMARY_BIBLIOGRAPHY_1080:
            bib_paras.append((f"• {ref}", 820, False, pal.text_hex, False))
        bib_box = _SlideTextBox(
            x_emu=_inch(6.40),
            y_emu=_inch(1.30),
            cx_emu=_inch(6.38),
            cy_emu=_inch(5.55),
            fill_hex=pal.surface_hex,
            border_hex=pal.border_hex,
            paragraphs=bib_paras,
        )
        slides.append(
            _SlideSpec(
                section_id="limitations_bibliography",
                title="Zakres ważności, ograniczenia i bibliografia naukowa",
                subtitle="Sekcja 7 · Jawne statusy ANALYTIC MODEL / APPROXIMATE / NOT VERIFIED oraz literatura DOI",
                text_boxes=[lim_box, bib_box],
                notes_commentary=(
                    "Podsumowanie założeń matematycznych noty 1080, granic ważności klasyfikatora "
                    "cylindrycznego i równania Thielego oraz kompletna bibliografia DOI."
                ),
                notes_provenance=_make_notes_prov("limitations_bibliography", ()),
            )
        )

    # Atomic staging write -> full OOXML/PNG/SHA-256 audit -> os.replace
    staging_path = final_path.parent / f"{final_path.name}.staging.{os.getpid()}.{uuid.uuid4().hex[:8]}.pptx"
    try:
        _write_ooxml_package(staging_path, slides, media_blobs, pal, study_name)
        audit = verify_pptx_integrity(
            staging_path,
            expected_slides=len(slides),
            expected_image_sha256=expected_shas,
        )
        os.replace(staging_path, final_path)
    finally:
        if staging_path.exists():
            try:
                staging_path.unlink()
            except OSError:
                pass

    report_id = f"pptx-{audit.sha256[:16]}"
    warnings_out = list(getattr(mode_result, "warnings", ()))
    return TopologicalPptxExportReceipt(
        schema_version="fullmag.topological_report_pptx.v1",
        report_id=report_id,
        download_path=f"/v2/analysis/reports/pptx/{report_id}",
        output_path=str(final_path),
        size_bytes=audit.size_bytes,
        sha256=audit.sha256,
        slide_count=audit.slide_count,
        notes_count=audit.notes_count,
        embedded_image_count=audit.embedded_image_count,
        verified_zip_integrity=audit.verified_zip_integrity,
        theme=cfg.theme,
        plot_provenance_summary=dict(prov_counts),
        omitted_sections=omitted_sections,
        warnings=tuple(warnings_out),
    )


__all__ = [
    "ALL_SECTIONS_ORDERED",
    "CAPTION_DATA_RENDER",
    "CAPTION_UI_CAPTURE",
    "MAX_MODE_ROWS_PER_SLIDE",
    "PRIMARY_BIBLIOGRAPHY_1080",
    "ParameterSeriesCaseInput",
    "ParameterSeriesFailedCase",
    "ParameterSeriesValidCase",
    "PlotProvenanceRecord",
    "PptxIntegrityAuditResult",
    "PptxReportConfig",
    "SLIDE_HEIGHT_EMU",
    "SLIDE_WIDTH_EMU",
    "TextureParameterSeriesSummary",
    "TopologicalPptxExportReceipt",
    "UiCaptureAttachment",
    "build_texture_parameter_series_summary",
    "export_topological_excitation_pptx",
    "extract_notes_provenance_json",
    "verify_pptx_integrity",
]
