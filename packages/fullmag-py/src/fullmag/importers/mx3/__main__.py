"""Module entrypoint for ``python -m mx3`` or ``python -m fullmag.importers.mx3``."""

from __future__ import annotations

from .cli import main

if __name__ == "__main__":  # pragma: no cover
    raise SystemExit(main())
