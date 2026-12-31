"""The local 3MS screen must not read an unverified archive."""
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts/analysis"))
import measure_magnetic_local_3ms_screen as screen


class Local3msSourceTests(unittest.TestCase):
    def test_refuses_changed_archive_before_reading_fields(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            store = root / "w0.zarr" / "main.zarr"
            store.mkdir(parents=True)
            (store / ".zgroup").write_text('{"zarr_format":2}')
            (root / "waveguide-series.json").write_text(json.dumps({
                "schema": "fullmag.waveguide_series_qualification.v1",
                "status": "measurement_gates_passed",
                "sources": {"w0": {"path": "/server/w0.zarr/main.zarr", "local_sha256": "0"*64}},
            }))
            output = root / "out.json"
            with patch.object(sys, "argv", ["screen", "--root", str(root), "--output", str(output)]):
                with self.assertRaisesRegex(ValueError, "archive differs"):
                    screen.main()
            self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
