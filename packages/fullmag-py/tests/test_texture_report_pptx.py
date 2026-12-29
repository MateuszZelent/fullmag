"""Unit, security, and OOXML integrity tests for pure-stdlib ECMA-376 .pptx report exporter (Task 19 / Spec 35)."""

from __future__ import annotations

import hashlib
import io
import json
import math
from pathlib import Path
import xml.etree.ElementTree as ET
import zipfile

import numpy as np
from PIL import Image
import pytest

from fullmag.analysis.nonlinear_spectroscopy import (
    BicoherenceConfig,
    compute_three_magnon_bicoherence,
)
from fullmag.analysis.pptx_report import (
    ParameterSeriesCaseInput,
    PlotProvenanceRecord,
    PptxReportConfig,
    UiCaptureAttachment,
    build_texture_parameter_series_summary,
    export_topological_excitation_pptx,
    extract_notes_provenance_json,
    verify_pptx_integrity,
)
from fullmag.analysis.textures_driven import compute_circular_dichroism_spectrum
from fullmag.analysis.thiele import ThieleFitConfig, fit_thiele_trajectory
from fullmag.analysis.topological_modes import (
    TopologicalModeConfig,
    TopologicalModeInput,
    classify_topological_modes,
)

P_NS = {"p": "http://schemas.openxmlformats.org/presentationml/2006/main",
        "a": "http://schemas.openxmlformats.org/drawingml/2006/main",
        "r": "http://schemas.openxmlformats.org/officeDocument/2006/relationships"}


def _make_sample_mode_result(num_modes: int = 19):
    radius = 120e-9
    axis = np.linspace(-radius, radius, 51, dtype=np.float64)
    xx, yy = np.meshgrid(axis, axis, indexing="xy")
    rr = np.hypot(xx, yy)
    phi = np.arctan2(yy, xx)
    mask = rr <= radius
    cos_t = np.exp(-(rr * rr) / (2.0 * (15e-9) ** 2))
    sin_t = np.sqrt(np.maximum(0.0, 1.0 - cos_t * cos_t))
    m0 = np.where(
        mask[..., None],
        np.stack([-sin_t * np.sin(phi), sin_t * np.cos(phi), cos_t], axis=-1),
        0.0,
    )

    inputs: list[TopologicalModeInput] = []
    for k in range(num_modes):
        m_ord = (k % 5) - 2
        env = np.sin(math.pi * np.clip(rr / radius, 0.0, 1.0)) if m_ord != 0 else np.cos(0.5 * math.pi * np.clip(rr / radius, 0.0, 1.0))
        vec = np.zeros((*xx.shape, 3), dtype=np.complex128)
        vec[..., 2] = np.where(mask, env * np.exp(1j * m_ord * phi), 0.0)
        inputs.append(
            TopologicalModeInput(
                mode_id=f"mode_{k:02d}",
                frequency_hz=(1.5 + 0.45 * k) * 1.0e9,
                mode_field=vec,
            )
        )

    return (
        classify_topological_modes(
            inputs,
            equilibrium=m0,
            x_coords_m=axis,
            y_coords_m=axis,
            active_mask=mask,
            config=TopologicalModeConfig(
                m_max=6,
                n_r=48,
                n_phi=128,
                r_min_m=4e-9,
                r_max_m=114e-9,
                projection="mz",
            ),
        ),
        m0,
        axis,
        mask,
    )


def _make_valid_ui_capture_png() -> tuple[bytes, str]:
    img = Image.new("RGBA", (320, 200), (24, 24, 37, 255))
    px = img.load()
    assert px is not None
    for y in range(40, 160):
        for x in range(60, 260):
            px[x, y] = ((x * 3) % 255, (y * 5) % 255, 210, 255)
    buf = io.BytesIO()
    img.save(buf, format="PNG")
    raw = buf.getvalue()
    return raw, hashlib.sha256(raw).hexdigest()


@pytest.mark.parametrize("theme", ["publication_light", "presentation_dark"])
def test_full_7_section_pptx_export_pagination_provenance_and_ooxml_integrity(
    tmp_path: Path,
    theme: str,
) -> None:
    """Exports complete 16:9 OOXML .pptx across all 7 sections, paginates 19 modes into <=14 rows/slide, and separates ui_capture vs data_render."""
    mode_res, m0, axis, mask = _make_sample_mode_result(num_modes=19)

    # Driven CD spectrum
    freqs = np.linspace(1.0e9, 10.0e9, 91)
    chi = np.zeros((freqs.size, 2, 2), dtype=np.complex128)
    chi_m = 8.0 * 0.2e9 / ((2.4e9 - freqs) + 1j * 0.2e9)
    chi_p = 6.0 * 0.2e9 / ((6.2e9 - freqs) + 1j * 0.2e9)
    chi[:, 0, 0] = chi[:, 1, 1] = 0.5 * (chi_p + chi_m)
    chi[:, 0, 1] = -0.5j * (chi_p - chi_m)
    chi[:, 1, 0] = -chi[:, 0, 1]
    cd_res = compute_circular_dichroism_spectrum(
        frequencies_hz=freqs, susceptibility_tensor=chi
    )

    # Thiele fit
    t_th = np.arange(80, dtype=np.float64) * 5.0e-12
    pos_th = np.column_stack([20e-9 * np.cos(2e9 * t_th), 20e-9 * np.sin(2e9 * t_th)])
    thiele_res = fit_thiele_trajectory(
        t_th,
        pos_th,
        known_gyrocoupling_z=-3.0e-14,
        config=ThieleFitConfig(model="massless", window_samples=11),
    )

    # 3MS bicoherence
    t_bi = np.arange(64 * 8, dtype=np.float64) * 10.0e-12
    df_bi = 1.0 / (64 * 10.0e-12)
    sig_bi = (
        np.cos(2 * math.pi * 6 * df_bi * t_bi)
        + np.cos(2 * math.pi * 9 * df_bi * t_bi)
        + np.cos(2 * math.pi * 15 * df_bi * t_bi)
    )
    bico_res = compute_three_magnon_bicoherence(
        t_bi,
        sig_bi,
        config=BicoherenceConfig(segment_samples=64, overlap_fraction=0.0, min_segments=6, surrogate_trials=4),
    )

    ui_png, ui_sha = _make_valid_ui_capture_png()
    out_file = tmp_path / f"vortex_report_{theme}.pptx"

    receipt = export_topological_excitation_pptx(
        output_path=out_file,
        mode_result=mode_res,
        equilibrium_m0=m0,
        x_coords_m=axis,
        y_coords_m=axis,
        active_mask=mask,
        circular_dichroism=cd_res,
        thiele_fit=thiele_res,
        bicoherence_result=bico_res,
        deep_dive_mode_ids=("mode_01", "mode_03"),
        ui_capture_attachments=(
            UiCaptureAttachment(
                slot_id="mode_01_viewport3d",
                target_mode_id="mode_01",
                png_bytes=ui_png,
                sha256=ui_sha,
                label="3D Viewport vortex mode_01",
            ),
        ),
        study_metadata={
            "study_name": "vortex_disk_spectroscopy",
            "run_id": "run-20261225-01",
            "stage_id": "eigen_vortex",
            "dataset_revision": "rev-7",
            "commit_sha": "3da71d2c3dbc4906f687d699604cb6cba668e044",
            "material": {"Ms": 8.0e5, "Aex": 1.3e-11, "alpha": 0.008},
            "requested_execution": {"backend": "fem", "device": "auto", "precision": "double", "mode": "strict"},
            "resolved_execution": {"backend": "fem", "device": "gpu", "precision": "double", "mode": "strict"},
        },
        config=PptxReportConfig(theme=theme, overwrite=False),
        allowed_root=tmp_path,
    )

    assert out_file.is_file()
    assert receipt.schema_version == "fullmag.topological_report_pptx.v1"
    assert receipt.verified_zip_integrity is True
    assert receipt.theme == theme
    assert receipt.size_bytes == out_file.stat().st_size
    assert receipt.sha256 == hashlib.sha256(out_file.read_bytes()).hexdigest()
    # 1 title + 1 eq + 1 spec + 2 paginated mode tables (14 + 5) + 2 deep-dive cards + 1 nonlinear + 1 limitations = 9 slides!
    assert receipt.slide_count == 9
    assert receipt.notes_count == 9
    assert receipt.embedded_image_count >= 6
    # Staging file cleaned up
    assert not list(tmp_path.glob("*.staging.*.pptx"))

    # Run standalone verifier
    audit = verify_pptx_integrity(out_file)
    assert audit.slide_count == 9
    assert audit.notes_count == 9

    # Inspect raw OOXML XML inside ZIP
    with zipfile.ZipFile(out_file, "r") as zf:
        assert zf.testzip() is None
        pres_xml = ET.fromstring(zf.read("ppt/presentation.xml"))
        sld_sz = pres_xml.find("p:sldSz", P_NS)
        assert sld_sz is not None
        assert sld_sz.attrib["cx"] == "12192000"  # 13.333333 in
        assert sld_sz.attrib["cy"] == "6858000"   # 7.5 in

        # Check mode table pagination: every <a:tbl> on mode-table slides has <= 15 <a:tr> (1 header + <= 14 data rows!)
        table_row_counts: list[int] = []
        all_slide_texts: list[str] = []
        for idx in range(1, receipt.slide_count + 1):
            s_xml = ET.fromstring(zf.read(f"ppt/slides/slide{idx}.xml"))
            txt = " ".join(t.text or "" for t in s_xml.findall(".//a:t", P_NS))
            all_slide_texts.append(txt)
            for tbl in s_xml.findall(".//a:tbl", P_NS):
                trs = tbl.findall("a:tr", P_NS)
                # Mode table slides contain mode_00 / mode_14
                tbl_txt = " ".join(t.text or "" for t in tbl.findall(".//a:t", P_NS))
                if "mode_" in tbl_txt:
                    data_rows = len(trs) - 1
                    assert 1 <= data_rows <= 14
                    table_row_counts.append(data_rows)

            # Every slide must have presenter notes with valid JSON provenance + python_script!
            n_xml = ET.fromstring(zf.read(f"ppt/notesSlides/notesSlide{idx}.xml"))
            n_txt = "\n".join(t.text or "" for t in n_xml.findall(".//a:t", P_NS))
            prov = extract_notes_provenance_json(n_txt)
            assert prov["run_id"] == "run-20261225-01"
            assert prov["execution"]["requested"]["device"] == "auto"
            assert prov["execution"]["resolved"]["device"] == "gpu"
            assert "export_topological_excitation_pptx" in prov["python_script"]

        assert table_row_counts == [14, 5]
        joined_deck_text = "\n".join(all_slide_texts)
        assert "render z zapisanych danych" in joined_deck_text
        assert "zrzut widoku UI" in joined_deck_text
        assert "ANALYTIC MODEL" in joined_deck_text
        assert "10.1103/PhysRevLett.30.230" in joined_deck_text


def test_optional_nonlinear_section_omission_and_parameter_series_summary(
    tmp_path: Path,
) -> None:
    """Omits empty nonlinear section with manifest reason, and builds multi-run parameter series isolating bad cases."""
    mode_res_1, m0, axis, mask = _make_sample_mode_result(num_modes=4)
    mode_res_2, _, _, _ = _make_sample_mode_result(num_modes=4)

    out_minimal = tmp_path / "minimal_no_nonlinear.pptx"
    rec_min = export_topological_excitation_pptx(
        output_path=out_minimal,
        mode_result=mode_res_1,
        equilibrium_m0=m0,
        x_coords_m=axis,
        y_coords_m=axis,
        active_mask=mask,
        deep_dive_mode_ids=("mode_00",),
        allowed_root=tmp_path,
    )
    assert "nonlinear_dynamics" in rec_min.omitted_sections

    # Multi-run parameter series: out-of-order DMI values + 1 corrupted run that must NOT drop valid runs!
    series = build_texture_parameter_series_summary(
        parameter_name="D_ind",
        parameter_unit_si="J/m^2",
        correspondence_rule="quantum_numbers_nr_m",
        cases=[
            ParameterSeriesCaseInput(
                case_id="dmi_high",
                parameter_value_si=2.0e-3,
                parameter_unit_si="J/m^2",
                mode_result=mode_res_2,
            ),
            ParameterSeriesCaseInput(
                case_id="dmi_corrupted",
                parameter_value_si=1.5e-3,
                parameter_unit_si="J/m^2",
                error_message="Incomplete Zarr chunk in stage relax",
            ),
            ParameterSeriesCaseInput(
                case_id="dmi_low",
                parameter_value_si=1.0e-3,
                parameter_unit_si="J/m^2",
                mode_result=mode_res_1,
            ),
        ],
    )
    assert [c.case_id for c in series.valid_cases] == ["dmi_low", "dmi_high"]
    assert len(series.failed_cases) == 1
    assert series.failed_cases[0].case_id == "dmi_corrupted"

    # Unit mismatch across sweep cases is rejected fail-closed
    with pytest.raises(ValueError, match="unit"):
        build_texture_parameter_series_summary(
            parameter_name="B_ext",
            parameter_unit_si="T",
            correspondence_rule="single_core",
            cases=[
                ParameterSeriesCaseInput(
                    case_id="b1",
                    parameter_value_si=0.05,
                    parameter_unit_si="mT",
                    mode_result=mode_res_1,
                )
            ],
        )

    # Series renders into Section 6 of PPTX cleanly!
    out_series = tmp_path / "series_deck.pptx"
    rec_ser = export_topological_excitation_pptx(
        output_path=out_series,
        mode_result=mode_res_1,
        equilibrium_m0=m0,
        x_coords_m=axis,
        y_coords_m=axis,
        active_mask=mask,
        parameter_series=series,
        deep_dive_mode_ids=("mode_00",),
        allowed_root=tmp_path,
    )
    assert "nonlinear_dynamics" not in rec_ser.omitted_sections
    assert verify_pptx_integrity(out_series).slide_count == rec_ser.slide_count


def test_security_refusals_path_traversal_symlink_overwrite_and_bad_sha(
    tmp_path: Path,
) -> None:
    """Rejects '..' traversal, escaping symlinks, implicit overwrite, and forged/mismatched ui_capture SHA-256."""
    mode_res, m0, axis, mask = _make_sample_mode_result(num_modes=3)
    allowed_dir = tmp_path / "exports"
    allowed_dir.mkdir()
    outside_dir = tmp_path / "outside_secret"
    outside_dir.mkdir()

    # 1. Path traversal '..' rejected
    with pytest.raises(ValueError, match="traversal|\\.\\."):
        export_topological_excitation_pptx(
            output_path=allowed_dir / ".." / "outside_secret" / "escape.pptx",
            mode_result=mode_res,
            equilibrium_m0=m0,
            x_coords_m=axis,
            y_coords_m=axis,
            allowed_root=allowed_dir,
        )

    # 2. Symlink escaping allowed_root rejected
    sym_link = allowed_dir / "link_out"
    sym_link.symlink_to(outside_dir, target_is_directory=True)
    with pytest.raises(ValueError, match="symlink|outside"):
        export_topological_excitation_pptx(
            output_path=sym_link / "via_symlink.pptx",
            mode_result=mode_res,
            equilibrium_m0=m0,
            x_coords_m=axis,
            y_coords_m=axis,
            allowed_root=allowed_dir,
        )

    # 3. Implicit overwrite rejected without modifying existing file!
    existing = allowed_dir / "existing.pptx"
    sentinel = b"EXISTING_PROTECTED_FILE"
    existing.write_bytes(sentinel)
    with pytest.raises(FileExistsError):
        export_topological_excitation_pptx(
            output_path=existing,
            mode_result=mode_res,
            equilibrium_m0=m0,
            x_coords_m=axis,
            y_coords_m=axis,
            config=PptxReportConfig(overwrite=False),
            allowed_root=allowed_dir,
        )
    assert existing.read_bytes() == sentinel

    # 4. Mismatched ui_capture SHA-256 rejected atomically without creating output file!
    ui_png, _ = _make_valid_ui_capture_png()
    bad_sha_out = allowed_dir / "bad_sha.pptx"
    with pytest.raises(ValueError, match="sha256|SHA-256"):
        export_topological_excitation_pptx(
            output_path=bad_sha_out,
            mode_result=mode_res,
            equilibrium_m0=m0,
            x_coords_m=axis,
            y_coords_m=axis,
            ui_capture_attachments=(
                UiCaptureAttachment(
                    slot_id="forged",
                    target_mode_id="mode_00",
                    png_bytes=ui_png,
                    sha256="0" * 64,
                    label="Forged digest",
                ),
            ),
            allowed_root=allowed_dir,
        )
    assert not bad_sha_out.exists()

    # 5. Direct path outside allowed_root rejected, provenance caption spoofing rejected, incomplete mode_result rejected
    with pytest.raises(ValueError, match="outside allowed_root"):
        export_topological_excitation_pptx(
            output_path=outside_dir / "direct_escape.pptx",
            mode_result=mode_res,
            equilibrium_m0=m0,
            x_coords_m=axis,
            y_coords_m=axis,
            allowed_root=allowed_dir,
        )

    with pytest.raises(ValueError, match="render z zapisanych danych"):
        PlotProvenanceRecord(
            slot_id="spoof1",
            media_name="image1.png",
            kind="data_render",
            caption="Mapa modów — zrzut widoku UI",
            sha256="a" * 64,
            width_px=200,
            height_px=200,
        )

    with pytest.raises(ValueError, match="zrzut widoku UI"):
        PlotProvenanceRecord(
            slot_id="spoof2",
            media_name="image2.png",
            kind="ui_capture",
            caption="Viewport — render z zapisanych danych",
            sha256="b" * 64,
            width_px=200,
            height_px=200,
        )

    with pytest.raises(ValueError, match="mode_result"):
        export_topological_excitation_pptx(
            output_path=allowed_dir / "incomplete.pptx",
            mode_result=object(),
            allowed_root=allowed_dir,
        )


def test_embedded_presenter_notes_python_script_executes_end_to_end(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Embedded notesSlide1.xml python_script executes verbatim (including theme= kwarg) and produces a verified PPTX."""
    mode_res, m0, axis, mask = _make_sample_mode_result(num_modes=4)
    initial_out = tmp_path / "initial_deck.pptx"
    export_topological_excitation_pptx(
        output_path=initial_out,
        mode_result=mode_res,
        equilibrium_m0=m0,
        x_coords_m=axis,
        y_coords_m=axis,
        active_mask=mask,
        theme="presentation_dark",
        allowed_root=tmp_path,
    )

    with zipfile.ZipFile(initial_out, "r") as zf:
        notes_xml = ET.fromstring(zf.read("ppt/notesSlides/notesSlide1.xml"))
    notes_txt = "\n".join(t.text or "" for t in notes_xml.findall(".//a:t", P_NS))
    prov = extract_notes_provenance_json(notes_txt)
    embedded_script = prov["python_script"]
    assert "theme='presentation_dark'" in embedded_script

    repro_dir = tmp_path / "repro_exec"
    repro_dir.mkdir()
    monkeypatch.chdir(repro_dir)
    exec(compile(embedded_script, "<notesSlide1.python_script>", "exec"), {"result": mode_res})

    reproduced_pptx = repro_dir / "initial_deck.pptx"
    assert reproduced_pptx.is_file()
    audit = verify_pptx_integrity(reproduced_pptx)
    assert audit.verified_zip_integrity is True
    assert audit.slide_count >= 5
