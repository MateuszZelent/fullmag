"""Read back the selected coupled eigenfields through their published descriptors."""
from __future__ import annotations

import json
import math
from pathlib import Path
import struct
from typing import Any


def check_selected_modes(root: Path, spectrum: dict[str, Any], samples: set[int], all_at: set[int]) -> list[dict[str, Any]]:
    """Check all modes at all_at and the union of raw 1 and tracked branch 0 at samples."""
    expected = []
    for sample in spectrum["samples"]:
        i = sample["sample_index"]
        for mode in sample["modes"]:
            j = mode["raw_mode_index"]
            selected = i in all_at or (i in samples and (j == 1 or mode["branch_id"] == 0))
            assert ("mode_fields" in mode) == selected, (i, j, mode["branch_id"], selected)
            if selected:
                path = root / mode["mode_artifact_path"]
                metadata = json.loads(path.read_text(encoding="utf-8"))
                assert metadata["mode_fields"] == mode["mode_fields"]
                assert metadata["sample_label"] == sample["sample_label"]
                assert metadata["compatibility_binary_payload_path"] == mode["mode_fields"]["delta_m"]["path"]
                expected.append(metadata)
    assert expected, "No selected modes reached the payload reader"
    assert len(list((root / "eigen/mode_fields").glob("sample_*/mode_*/vector.bin"))) == len(expected)
    return expected


def field(root: Path, mode: dict[str, Any], name: str, shape: tuple[int, ...]) -> tuple[float, ...]:
    entry = mode["mode_fields"][name]
    assert entry["layout"]["shape"] == list(shape)
    assert entry["dtype"] == "<f8" and entry["complex_order"] == ["real", "imag"]
    values = tuple(x for (x,) in struct.iter_unpack("<d", (root / entry["path"]).read_bytes()))
    assert math.prod(shape) == len(values) and all(math.isfinite(x) for x in values)
    return values
