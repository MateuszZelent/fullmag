"""Audit manually read triangle centers, Bloemen (1993), Fig. 4.17, series C.

Graph coordinates in pixels of the crop described below. No line samples,
multilayer circles, series A squares or rescaled (>25 angstrom) points.
The full-resolution scan cannot resolve a unique symbol near 7 angstrom.
"""

import argparse
import csv
import hashlib
import io
from pathlib import Path

PDF_SHA256 = "99391b9bbd75b9b4ee4716f0e2e265cfdd804b4e14c55c49f408732da50d1028"
# Recorded centers. Rounding covers the location of the triangle, not instrument error.
CENTERS = [
    (240, 305),
    (306, 675),
    (435, 849),
    (501, 1230),
    (566, 1252),
    (631, 1175),
    (696, 1065),
    (759, 975),
]


def reconstruct():
    # 0,10,20 angstrom ticks (scan distortion) and 0,±0.4 mJ/m² ticks.
    out = io.StringIO()
    w = csv.writer(out, lineterminator="\n")
    w.writerow(["x_px", "y_px", "d_nm", "j1_mJ_m2", "d_read_nm", "j1_read_mJ_m2"])
    for x, y in CENTERS:
        d = (x - 54) / 440 if x <= 494 else 1 + (x - 494) / 444
        # The ordinate is -J. Equation 4.21 uses -2J cos(theta).
        j1 = 2 * (y - 1051) * 0.4 / 362
        w.writerow([x, y, f"{d:.2f}", f"{j1:.2f}", "0.05", "0.05"])
    return out.getvalue()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--pdf", type=Path, help="Verify source and render the original axes for visual inspection"
    )
    parser.add_argument("--crop", type=Path)
    args = parser.parse_args()
    if args.pdf:
        if hashlib.sha256(args.pdf.read_bytes()).hexdigest() != PDF_SHA256:
            raise ValueError("Unexpected TU/e PDF")
        if args.crop:
            import pypdfium2

            doc = pypdfium2.PdfDocument(str(args.pdf))
            doc[122].render(scale=9, crop=(98, 160, 235, 332)).to_pil().save(args.crop)
    if Path(__file__).with_name("co_bloemen.csv").read_text() != reconstruct():
        raise ValueError("Fig. 4.17 transcription differs")
    print("Fig. 4.17 coordinates and energy convention verified")
