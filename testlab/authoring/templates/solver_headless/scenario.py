"""Neutral TestLab solver_headless template (testlab/v1).

Runner-solver invokes this script through the registered product adapter
with an isolated output directory supplied via TESTLAB_OUTPUT_DIR.
"""

from __future__ import annotations

import json
import os
from pathlib import Path


def main() -> None:
    output_dir = Path(os.environ.get("TESTLAB_OUTPUT_DIR", "output"))
    output_dir.mkdir(parents=True, exist_ok=True)
    summary_path = output_dir / "result_summary.json"
    summary_path.write_text(
        json.dumps(
            {
                "schema": "testlab.neutral-result.v1",
                "scalar_value": 1.0,
                "unit": "1",
            },
            indent=2,
        )
        + "\n",
        encoding="utf-8",
    )


if __name__ == "__main__":
    main()
