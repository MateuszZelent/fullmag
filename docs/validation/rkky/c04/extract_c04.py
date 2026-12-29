"""Reproduce Fig. 1(a) and Fig. 2(b) measured-plot readouts from the PRB PDF.

Run with Python and pypdf, passing --pdf PATH. Outputs go beside
this script. No simulation paths, fitted model curves, or PIMM symbols enter
the output.
"""

import argparse
import csv
import hashlib
from pathlib import Path

from pypdf import PdfReader
from pdf_paths import paths

HERE = Path(__file__).resolve().parent
SHA256 = "87041cbe4fb96bcc9c8f1de7a3d4b19796d8b447af596071122d6a80a08c6657"
DOI = "10.1103/PhysRevB.76.104414"
URL = "https://epub.uni-regensburg.de/14927/1/Belmeguenai-PRB07.pdf"


def subpaths(segments):
    groups = []
    for op, xy in segments:
        if op == "m":
            groups.append([])
        if op not in ("m", "l"):
            raise ValueError(f"Unexpected segment in loop: {op}")
        groups[-1].append(xy)
    return groups


def intersect(points, value, axis):
    hits = []
    for a, b in zip(points, points[1:]):
        if a[axis] != b[axis] and min(a[axis], b[axis]) <= value <= max(a[axis], b[axis]):
            t = (value - a[axis]) / (b[axis] - a[axis])
            hits.append(a[1 - axis] + t * (b[1 - axis] - a[1 - axis]))
    if not hits or max(hits) - min(hits) > 0.02:
        raise ValueError(f"Ambiguous intersection {value}: {hits}")
    return sum(hits) / len(hits)


def write_csv(name, fields, rows):
    with (HERE / name).open("w", encoding="utf-8", newline="") as stream:
        writer = csv.DictWriter(stream, fieldnames=fields, lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def loop_readout(page):
    trace = next(p for p in paths(page) if p["index"] == 5433)
    assert trace["paint"] == "S" and trace["style"]["d"] == "[[], 0]"
    groups = subpaths(trace["segments"])
    assert len(groups) == 86 and len(groups[0]) == 102 and len(groups[1]) == 105
    # First two subpaths are the continuous easy-axis branches. Remaining
    # short subpaths are dashes of the offset hard-axis trace, or its parts.
    # x ticks: -1500, +1500 Oe; y ticks: 0, +/-1.
    x0 = 445.171
    xs = (532.845 - 357.497) / 3000
    y0 = 662.779
    ys = 64.914
    fields = [-1200, -800, -500, -300, -150, -75, -25, 25, 75, 150, 300, 500, 800, 1200]
    magnetizations = [-0.6, -0.4, -0.2, 0, 0.2, 0.4, 0.6]
    rows = []
    for group, direction in zip(groups[:2], ("decreasing_H", "increasing_H")):
        samples = []
        for field in fields:
            y = intersect(group, x0 + field * xs, 0)
            samples.append((field, (y - y0) / ys, "linear_intersection_at_H"))
        for mag in magnetizations:
            x = intersect(group, y0 + mag * ys, 1)
            samples.append(((x - x0) / xs, mag, "linear_intersection_at_M"))
        for h, m, method in sorted(samples, reverse=direction == "decreasing_H"):
            rows.append(
                dict(
                    ru_nm="0.49",
                    branch=direction,
                    H_Oe=f"{h:.1f}",
                    M_over_Ms=f"{m:.3f}",
                    read_H_halfwidth_Oe="6.2",
                    read_M_halfwidth="0.006",
                    measurement_uncertainty="not_reported",
                    source_figure="1a",
                    method=method,
                    doi=DOI,
                    source_url=URL,
                )
            )
    return rows


def fmr_readout(page):
    # White-filled outlined triangle and circle symbols are VNA-FMR.
    # The filled symbols are PIMM. The legend and inset are excluded by
    # operator range and by selecting H > 200 Oe in the 14.8-A panel.
    candidates = {"acoustic": [], "optic": []}
    for p in paths(page):
        x, y, X, Y = p["bbox"]
        if not (
            13900 < p["index"] < 16230
            and p["paint"] == "f*"
            and p["style"].get("g") == "[1]"
            and 363 < x < X < 518
            and 451 < y < Y < 575
            and 2.2 < X - x < 3.1
            and 2.4 < Y - y < 3.0
        ):
            continue
        mode = "optic" if any(op == "c" for op, _ in p["segments"]) else "acoustic"
        # Bounding-box centre of marker, expressed in the plot's axis units.
        h = ((x + X) / 2 - 363.535) / (517.585 - 363.535) * 700
        f = ((y + Y) / 2 - 451.397) / (575.235 - 451.397) * 8
        if 200 < h < 670:
            candidates[mode].append((h, f, p["index"]))
    rows = []
    for target in (285, 360, 480, 600):
        for mode in ("acoustic", "optic"):
            h, f, index = min(candidates[mode], key=lambda v: abs(v[0] - target))
            assert abs(h - target) < 5
            rows.append(
                dict(
                    ru_nm="1.48",
                    mode=mode,
                    H_Oe=f"{h:.1f}",
                    frequency_GHz=f"{f:.2f}",
                    read_H_halfwidth_Oe="6.5",
                    read_frequency_halfwidth_GHz="0.09",
                    measurement_uncertainty="not_reported",
                    technique="VNA-FMR",
                    source_figure="2b",
                    method="open_marker_bbox_centre",
                    pdf_paint_op=index,
                    doi=DOI,
                    source_url=URL,
                )
            )
    return rows


def main():
    if not __debug__:
        raise RuntimeError("Enable assertions")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pdf", type=Path, required=True)
    args = parser.parse_args()
    if hashlib.sha256(args.pdf.read_bytes()).hexdigest() != SHA256:
        raise SystemExit("Unexpected PDF SHA-256; check the source version.")
    reader = PdfReader(args.pdf)
    loop = loop_readout(reader.pages[2])
    fmr = fmr_readout(reader.pages[3])
    write_csv("fig1a_easy_axis.csv", list(loop[0]), loop)
    write_csv("fig2b_vna_fmr.csv", list(fmr[0]), fmr)
    print(f"Wrote {len(loop)} easy-axis and {len(fmr)} VNA-FMR readouts.")


if __name__ == "__main__":
    main()
