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
