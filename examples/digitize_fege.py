"""Read the visible Fig. 2 markers in Song et al., doi:10.1038/s41467-024-49976-6.

Use the open-access PDF (PMC11224351, version 1), Poppler, Pillow, NumPy
and SciPy. The output is a digitization, with no imputed hidden measurements.
"""

import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile

import numpy as np
from PIL import Image
from scipy import ndimage, signal

PDF_SHA256 = "30447c60bb1b341332037e4bb53a8a953b694ec54ae73e7fcf3e227167b6ec88"


def rgb(path):
    with Image.open(path) as image:
        return np.asarray(image.convert("RGB"), dtype=float).transpose(2, 0, 1)


def extract(pdf: Path):
    if hashlib.sha256(pdf.read_bytes()).hexdigest() != PDF_SHA256:
        raise ValueError("The page and pixel coordinates require the PMC version 1 PDF")
    with tempfile.TemporaryDirectory() as directory:
        folder = Path(directory)
        page = ["-f", "3", "-l", "3"]
        subprocess.run(["pdfimages", "-png", *page, pdf, folder / "fig"], check=True)
        for tag, y, w, h in [("dots", 1730, 2680, 105), ("bar", 1570, 360, 115)]:
            subprocess.run(["pdftoppm", *page, "-singlefile", "-r", "600", "-png",
                            "-x", "1200", "-y", str(y), "-W", str(w), "-H", str(h),
                            pdf, folder / tag], check=True)

        # Panel a. The arrowhead is smaller than the 17 circular markers.
        r, g, b = rgb(folder / "dots.png")
        labels, count = ndimage.label((r > 230) & (g > 220) & (b < 80))
        centres = sorted(round(float(np.where(mask)[1].mean()), 2)
                         for label in range(1, count + 1)
                         if (mask := labels == label).sum() > 750)
        bar = rgb(folder / "bar.png")[0, 80, 50:250]
        scale = int(np.count_nonzero(bar > 240))
        if len(centres) != 17 or not 114 <= scale <= 118:
            raise ValueError("Check Fig. 2a registration and the 200 nm scale bar")

        # Panel b. Match the white glint on an isolated marker in the original
        # 526 x 307 image. This works even when the blue circles overlap.
        r = rgb(folder / "fig-002.png")[0]
        template = r[36:43, 274:281]
        squared = signal.correlate2d(r*r, np.ones_like(template), "same")
        squared -= 2 * signal.correlate2d(r, template, "same")
        squared += (template**2).sum()
        rms = np.sqrt(np.maximum(0, squared / template.size))
        matches = (rms == ndimage.minimum_filter(rms, size=5)) & (rms < 55)
        # Glints sit ~3 px above and left of marker centres. Axis ticks
        # (40,80 GA/m²) at x=(52.5,262.5), (0,60 m/s) at y=(300,1).
        points = []
        for y, x in zip(*np.where(matches)):
            j = 40 + (x + 3.25 - 52.5) * 40 / 210
            v = (300 - y - 3.25) * 60 / 299
            if j >= 55:
                points.append([round(float(j), 1), round(float(v), 1)])
        return {
            "doi": "10.1038/s41467-024-49976-6",
            "pdf_sha256": PDF_SHA256,
            "fig2a_x_px": centres,
            "fig2a_bar_200nm_px": scale,
            "fig2b_visible_J_GA_m2_v_m_s": sorted(points),
        }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pdf", type=Path)
    args = parser.parse_args()
    print(json.dumps(extract(args.pdf), indent=2))
