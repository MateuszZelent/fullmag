"""Regression tests for the same measured-data adapter used by the API."""
import hashlib
import io
import zipfile
from pathlib import Path

import pytest

from fullmag.analysis.textures.report_job import export_texture_report


def _result(frequency_hz=1.25e9):
    return {
        "manifest": {
            "result_id": "result-1",
            "source": {"source_id": "film", "content_sha256": "a" * 64},
            "operation": "classify_modes",
            "completeness": {"is_complete": True},
            "mode_classification": {"modes": [
                {"mode_id": "peak-a", "frequency_hz": frequency_hz, "m": -1},
                {"mode_id": "peak-b", "frequency_hz": 7.3e9, "m": 0}
            ]},
        },
        "selected_mode_ids": ["peak-a"],
        "include_sections": ["spectrum_multiplets", "classification_table"],
    }


def _slides(path):
    with zipfile.ZipFile(path) as deck:
        xml = b"\n".join(deck.read(x) for x in deck.namelist() if x.startswith("ppt/slides/slide"))
        images = [deck.read(x) for x in deck.namelist() if x.startswith("ppt/media/")]
    return xml, images


def test_reports_change_with_measured_frequency_and_mode_selection(tmp_path: Path):
    outputs = []
    for i, f in enumerate((1.25e9, 9.34e9)):
        path = tmp_path / f"report-{i}.pptx"
        report = export_texture_report({**_result(f), "output_path": str(path)})
        assert report["slide_count"] == report["notes_count"] == 2
        assert report["sha256"] == hashlib.sha256(path.read_bytes()).hexdigest()
        assert report["data_render_count"] == 1
        xml, images = _slides(path)
        assert b"peak-a" in xml and b"peak-b" not in xml
        assert len(images) == 1
        outputs.append((xml, images[0]))
    assert outputs[0][0] != outputs[1][0]
    assert outputs[0][1] != outputs[1][1]


@pytest.mark.parametrize("damage", ["shared_theme", "missing_style"])
def test_powerpoint_master_theme_regressions(tmp_path: Path, damage: str):
    from xml.etree import ElementTree as ET
    from fullmag.analysis.pptx_report import verify_pptx_integrity

    path = tmp_path / "report.pptx"
    export_texture_report({**_result(), "output_path": str(path)})
    assert verify_pptx_integrity(path).notes_count == 2
    with zipfile.ZipFile(path) as deck:
        parts = {k: deck.read(k) for k in deck.namelist()}
    if damage == "shared_theme":
        key = "ppt/notesMasters/_rels/notesMaster1.xml.rels"
        parts[key] = parts[key].replace(b"theme2.xml", b"theme1.xml")
        error = "separate theme parts"
    else:
        key = "ppt/theme/theme2.xml"
        theme = ET.fromstring(parts[key])
        fill = theme.find(".//{http://schemas.openxmlformats.org/drawingml/2006/main}fillStyleLst")
        assert fill is not None and len(fill) == 3
        fill.remove(fill[-1])
        parts[key] = ET.tostring(theme)
        error = "Incomplete theme style matrix"
    broken = tmp_path / "bad.pptx"
    with zipfile.ZipFile(broken, "w") as deck:
        for name, content in parts.items():
            deck.writestr(name, content)
    with pytest.raises(ValueError, match=error):
        verify_pptx_integrity(broken)


def test_rejects_missing_result_mode_or_section_without_publishing(tmp_path: Path):
    path = tmp_path / "report.pptx"
    for args in ({}, {**_result(), "selected_mode_ids": ["missing"]},
                 {**_result(), "include_sections": ["unknown"]}):
        with pytest.raises(ValueError):
            export_texture_report({**args, "output_path": str(path)})
        assert not path.exists()


def test_trajectory_report_includes_exact_ui_capture(tmp_path: Path):
    from PIL import Image

    path = tmp_path / "motion.pptx"
    buf = io.BytesIO()
    Image.linear_gradient("L").save(buf, "PNG")
    shot = buf.getvalue()
    records = [{"track_id": "x", "source_time_s": i * 1e-9, "segment_id": "a",
                "unwrapped_m": [i * 1e-8, 0.0], "q_local": -0.98} for i in range(3)]
    result = export_texture_report({
        "output_path": str(path), "samples": records, "analysis_id": "test",
        "include_sections": ["tracks"], "ui_captures": [
            {"slot_id": "core", "label": "Map", "png_bytes": shot}
        ],
    })
    assert result["data_render_count"] == result["ui_capture_count"] == 1
    assert shot in _slides(path)[1]


def _comparison_fixture(result_id="primary", last=2e-9):
    support = {"object_id": "film", "plane": "xy", "slice_mode": "layer",
               "slice_coordinate_m": None, "layer_index": 0, "u_axis": [1., 0., 0.],
               "v_axis": [0., 1., 0.], "normal": [0., 0., 1.], "discretization": "fdm",
               "method_id": "fdm", "periodic_axes": [False, False, False], "roi_bounds_m": None}
    preview = {"schema_version": "fullmag.texture_report_preview.v1", "settings_sha256": "b" * 64,
               "tracks": {"original_count": 0, "sampling": "none", "items": []},
               "modes": {"original_count": 0, "sampling": "none", "items": []},
               "metrics": [], "series": [{"key": "s_m", "label": "Along guide", "x_unit": "s",
                 "y_unit": "m", "original_count": 3, "sampling": "none",
                 "points": [{"index": i, "x": i * 1e-9, "y": i * last / 2} for i in range(3)]}]}
    return {"result_id": result_id, "source": {"source_id": result_id, "source_kind": "saved_run",
            "content_sha256": "a" * 64, "stage_id": "pulse", "dataset_id": "m"}, "operation": "waveguide", "support": support,
            "algorithm_version": "v2", "completeness": {"is_complete": True, "recorded_sample_count": 3},
            "report_preview": preview,
            "summary": {"operation": "waveguide", "s_m": [0., 1e-9, 2e-9],
                        "times_s": [0., 1e-9, 2e-9], "u_m": [0., None, 1e-9],
                        "scattering": {"frequencies_hz": [4e9, 5e9, 6e9],
                                      "transmission_power": [0.8, None, 0.6],
                                      "relative_phase_shift_rad": [0.33, None, 0.9]}}}


def test_specialized_charts_and_result_comparison_require_matching_evidence(tmp_path: Path):
    doc, second = _comparison_fixture(), _comparison_fixture("matched-reference", 4e-9)
    path = tmp_path / "compare.pptx"
    spec = dict(manifest=doc, report_preview=doc["report_preview"], output_path=str(path), include_sections=["waveguide"])
    for other in (doc, {**second, "operation": "track"},
                  {**second, "algorithm_version": "v3"},
                  {**second, "source": {**second["source"], "source_kind": "active_session"}},
                  {**second, "source": {**second["source"], "dataset_id": "H"}},
                  {**second, "support": {**second["support"], "object_id": "other-film"}},
                  {**second, "support": {**second["support"], "normal": [0., 1., 0.]}},
                  {**second, "completeness": {"is_complete": False}},
                  {**second, "report_preview": {}},
                  {**second, "report_preview": {**second["report_preview"], "settings_sha256": "c" * 64}},
                  {**second, "source": {**second["source"], "content_sha256": "unknown"}}):
        with pytest.raises(ValueError):
            export_texture_report({**spec, "comparison_results": [other]})
        assert not path.exists()
    receipt = export_texture_report({**spec, "comparison_results": [second]})
    assert receipt["data_render_count"] == 4
    assert b"matched-reference" in _slides(path)[0]


def test_comparison_plot_depends_on_reference_measurements(tmp_path: Path):
    primary = _comparison_fixture()
    images = []
    for i, value in enumerate((4e-9, 8e-9)):
        other = _comparison_fixture("reference", value)
        path = tmp_path / f"comparison-{i}.pptx"
        export_texture_report({"manifest": primary, "report_preview": primary["report_preview"],
                               "comparison_results": [other], "output_path": str(path),
                               "include_sections": ["waveguide"]})
        images.append(_slides(path)[1])
    assert len(images[0]) == len(images[1]) == 4
    assert sum(a != b for a, b in zip(images[0], images[1])) == 1


def test_mode_comparison_and_scalar_units_are_measured(tmp_path: Path):
    import copy

    primary = _comparison_fixture()
    primary["operation"] = "classify_modes"
    primary["summary"] = {}
    primary["mode_classification"] = {"modes": [{"mode_id": "selected", "frequency_hz": 2e9, "m": -1}]}
    preview = primary["report_preview"]
    preview["series"] = []
    preview["modes"] = {"original_count": 1, "sampling": "none", "items": [
        {"mode_id": "selected", "frequency_hz": 2e9, "m": -1, "purity": 0.9}]}
    preview["metrics"] = [{"key": "mean_psi6_abs", "label": "Mean local |psi6|", "unit": "1", "value": 0.8}]
    other = copy.deepcopy(primary)
    other["result_id"] = "reference"
    other["source"]["source_id"] = "reference"
    other["report_preview"]["modes"]["items"][0]["frequency_hz"] = 4e9
    other["report_preview"]["metrics"][0]["value"] = 0.5
    path = tmp_path / "modes.pptx"
    receipt = export_texture_report({"manifest": primary, "report_preview": preview,
                                     "comparison_results": [other], "output_path": str(path),
                                     "include_sections": ["nonlinear_dynamics"]})
    xml, images = _slides(path)
    assert receipt["data_render_count"] == 1
    assert b"Comparable scalar measurements" in xml and b"Mean local |psi6|" in xml
    assert b"0.8" in xml and b"0.5" in xml and len(images) == 1


def test_comparison_rejects_untraceable_sampling_and_wrong_units(tmp_path: Path):
    import copy

    primary = _comparison_fixture()
    for mutation in ("sampling", "units", "empty"):
        other = copy.deepcopy(_comparison_fixture("reference"))
        series = other["report_preview"]["series"][0]
        if mutation == "sampling":
            series["original_count"] = 1000
        elif mutation == "units":
            series["y_unit"] = "nm"
        else:
            other["report_preview"]["series"] = []
        path = tmp_path / f"{mutation}.pptx"
        with pytest.raises(ValueError):
            export_texture_report({"manifest": primary, "report_preview": primary["report_preview"],
                                   "comparison_results": [other], "output_path": str(path),
                                   "include_sections": ["waveguide"]})
        assert not path.exists()


def test_requested_lattice_coordinates_are_rendered(tmp_path: Path):
    result = export_texture_report({
        "analysis_id": "lattice", "include_sections": ["lattice"], "output_path": str(tmp_path / "sites.pptx"),
        "summary": {"positions_m": [[0., 1e-9], [1e-9, 2e-9]], "coordination_numbers": [1, 1]},
    })
    assert result["data_render_count"] == 1

def test_bound_provenance_is_written_to_notes_and_mismatches_are_rejected(tmp_path: Path):
    result = _result()
    manifest = result["manifest"]
    manifest["cache_key"] = "a" * 64
    manifest["source"].update(run_id="run-1", stage_id="stage-1", dataset_revision="rev-3")
    manifest["provenance"] = {
        "requested_execution": {"backend": "auto"},
        "resolved_execution": {"backend": "fdm"},
        "requested_analysis_device": "auto", "resolved_analysis_device": "cpu",
    }
    binding = {
        "result_id": manifest["result_id"], "result_cache_key": manifest["cache_key"],
        **{key: manifest["source"].get(key) for key in ("source_id", "run_id", "stage_id", "dataset_revision")},
        **manifest["provenance"],
    }
    path = tmp_path / "bound.pptx"
    export_texture_report({**result, "output_path": str(path), "provenance_binding": binding})
    with zipfile.ZipFile(path) as deck:
        notes = deck.read("ppt/notesSlides/notesSlide1.xml").decode()
    for value in ("run-1", "stage-1", "rev-3", "requested_execution",
                  "resolved_execution", "requested_analysis_device", "resolved_analysis_device", "a" * 64):
        assert value in notes
    for key in binding:
        bad_path = tmp_path / ("bad-" + key + ".pptx")
        with pytest.raises(ValueError, match="provenance"):
            export_texture_report({**result, "output_path": str(bad_path),
                                   "provenance_binding": {**binding, key: "wrong"}})
        assert not bad_path.exists()
