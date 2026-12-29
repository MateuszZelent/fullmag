"""Supervised entry point for Analyze Studio's FDM Bloch job."""

import json
from pathlib import Path
import sys

from . import solve


def main():
    request = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
    solve(request["path"], sys.argv[2], route=request["route"], intervals=request["intervals"],
          count=request["count"])


if __name__ == "__main__":
    main()
