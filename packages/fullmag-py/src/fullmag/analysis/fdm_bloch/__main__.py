"""Supervised entry point for Analyze Studio's FDM Bloch job."""

import json
from pathlib import Path
import sys

from . import _solve


def main():
    request = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
    # Only the trusted supervisor may identify a local project store.
    store = Path(sys.argv[3]) if len(sys.argv) == 4 else None
    _solve(request["path"], sys.argv[2], request["route"], request["intervals"], request["count"], store)


if __name__ == "__main__":
    main()
