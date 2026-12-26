"""Read the visible Fig. 2, Fig. 3c and Fig. S8 markers in Song et al., doi:10.1038/s41467-024-49976-6.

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


def figure3(pdf, folder):
    """Sample the centre of the printed trajectory, excluding labels and inset."""
    target = folder / "trace"
    subprocess.run(["pdftoppm", "-f", "4", "-l", "4", "-singlefile", "-r", "600",
                    "-png", "-x", "2660", "-y", "1060", "-W", "1200", "-H", "670",
                    pdf, target], check=True)
    r, g, b = rgb(target.with_suffix(".png"))
    yellow = (r - b > 55) & (g - b > 50) & (abs(r - g) < 35)
    values = []
    # Ticks at x=104 and 1127 (0, 125 ns), y=562 and 181 (0, 150 nm).
    for t in range(5, 126, 5):
        x = round(104 + (1127 - 104) * t / 125)
        if t == 5:
            mask, lo, hi = r < 80, 444, 471
        elif t <= 25:
            mask, lo, hi = yellow, 310, 445
        else:
            mask, lo, hi = yellow, 150, 357 if t <= 30 else 325 if t <= 40 else 275
        y = np.where(mask[lo:hi, x-5:x+6])[0] + lo
        centre = (y.min() + y.max()) / 2
        values.append([t, round(float((562 - centre) * 150 / 381), 1)])
    return values


def supplement(pdf, folder):
    """Sample S8 after switch-off, past the dashed guide at t=5 ns."""
    if hashlib.sha256(pdf.read_bytes()).hexdigest() != (
        "471650bd88416177e90044e8e977f8b92e4a6745a92dcead0af30d8761fd552e"
    ):
        raise ValueError("Expected the Supplementary Information from PMC version 1")
    target = folder / "s8"
    subprocess.run(["pdftoppm", "-f", "15", "-l", "15", "-singlefile", "-r", "420",
                    "-png", "-x", "288", "-y", "320", "-W", "2840", "-H", "1170",
                    pdf, target], check=True)
    r, g, b = rgb(target.with_suffix(".png"))
    mask = (r - b > 45) & (g - b > 50) & (abs(r - g) < 45)
    result = {}
    # Positions and pixel/nm scale in the quarter-size preview.
    for key, x0, y0, scale, lo, hi in (("s8a", 108, 151, 6.31, 80, 190),
                                       ("s8b", 416, 210, 2.55, 92, 162)):
        points = []
        for t in range(10, 151, 5):
            x = round((x0 + t * 242.5 / 150) * 4)
            y = np.where(mask[lo*4:hi*4, x-2:x+3])[0] / 4 + lo
            points.append([t, round(float((y0 - (y.max() + y.min()) / 2) / scale), 1)])
        result[key + "_time_ns_d_nm"] = points
    return result


def extract(pdf: Path, si: Path):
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
            **supplement(si, folder),
            "fig3c_time_ns_d_nm": figure3(pdf, folder),
            "fig2a_x_px": centres,
            "fig2a_bar_200nm_px": scale,
            "fig2b_visible_J_GA_m2_v_m_s": sorted(points),
        }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pdf", type=Path)
    parser.add_argument("supplement", type=Path)
    args = parser.parse_args()
    print(json.dumps(extract(args.pdf, args.supplement), indent=2))
