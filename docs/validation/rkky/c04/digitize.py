"""Reproduce the pure-Ru series in Fig. 3A/B from the open-access PDF.

Usage: python digitize.py [--pdf PATH] [--check]
Requires pypdf. Without --pdf, the source is fetched into memory.
"""

import argparse
import csv
import hashlib
import io
from pathlib import Path
from urllib.request import urlopen

from pypdf import PdfReader
from pypdf.generic import ContentStream


SOURCE = "https://pmc-oa-opendata.s3.amazonaws.com/PMC7688329.1/PMC7688329.1.pdf"
SHA256 = "93dbd34ef832b9224782b22cc35fc848b3c5a7e78fbea7711b213c308f10089a"
OUTPUT = Path(__file__).with_name("co_ru_fig3.csv")
FIELDS = ["d_nm", "j1_mJ_m2", "j2_mJ_m2", "j1_err_mJ_m2", "j2_err_mJ_m2"]
IDENTITY = (1.0, 0.0, 0.0, 1.0, 0.0, 0.0)


def compose(m, n):
    a, b, c, d, e, f = m
    A, B, C, D, E, F = n
    return (
        a * A + c * B,
        b * A + d * B,
        a * C + c * D,
        b * C + d * D,
        a * E + c * F + e,
        b * E + d * F + f,
    )


def transform(m, x, y):
    a, b, c, d, e, f = m
    return a * x + c * y + e, b * x + d * y + f


def ru_markers(pdf):
    """Find gray filled circular paths in the two left-hand plot panels."""
    reader = PdfReader(io.BytesIO(pdf))
    ops = ContentStream(reader.pages[2].get_contents(), reader).operations
    matrix, fill, stack = IDENTITY, (), []
    points, curves, markers = [], 0, []
    numeric = {b"cm", b"m", b"l", b"c", b"v", b"y", b"re", b"scn", b"rg", b"g", b"k"}
    paint = {b"S", b"s", b"f", b"F", b"f*", b"B", b"B*", b"b", b"b*", b"n"}
    for args, op in ops:
        a = [float(v) for v in args] if op in numeric else []
        if op == b"q":
            stack.append((matrix, fill))
        elif op == b"Q":
            matrix, fill = stack.pop()
        elif op == b"cm":
            matrix = compose(matrix, a)
        elif op in {b"scn", b"rg", b"g", b"k"}:
            fill = tuple(round(v, 3) for v in a)
        elif op in {b"m", b"l", b"c", b"v", b"y"}:
            curves += int(op == b"c")
            points.extend(transform(matrix, *a[i : i + 2]) for i in range(0, len(a), 2))
        elif op == b"re":
            x, y, w, h = a
            points.extend(
                transform(matrix, X, Y) for X, Y in [(x, y), (x + w, y), (x + w, y + h), (x, y + h)]
            )
        elif op in paint:
            if op == b"f" and fill == (0.502, 0.502, 0.502) and curves == 8 and points:
                xs, ys = zip(*points)
                x, y = (min(xs) + max(xs)) / 2, (min(ys) + max(ys)) / 2
                # Exclude the gray legend symbol and all other panels.
                if 110 < x < 193 and (620 < y < 695 or 530 < y < 545):
                    markers.append((x, y))
            points, curves = [], 0
    return sorted((x, y) for x, y in markers if y > 620), sorted(
        (x, y) for x, y in markers if y < 545
    )


def render_csv(pdf):
    a, b = ru_markers(pdf)
    if len(a) != 8 or len(b) != 8 or any(abs(u[0] - v[0]) > 0.01 for u, v in zip(a, b)):
        raise ValueError("Unexpected marker count or thickness mismatch")
    out = io.StringIO(newline="")
    writer = csv.writer(out, lineterminator="\n")
    writer.writerow(FIELDS)
    for (x, ya), (_, yb) in zip(a, b):
        # Axis ticks in PDF points: x=115.454 at 0.4 nm, x=237.004
        # at 1.4 nm. The respective y zero/one ticks are below.
        d = 0.4 + (x - 115.454) / 121.550
        j1 = -(ya - 644.369) / 9.4034
        j2 = -(yb - 536.188) / 16.3537
        # The paper uses positive J in E=+J1*c+J2*c^2.
        # Fullmag uses E=-J1*c-J2*c^2, so both coefficients change sign.
        def fmt(value):
            return f"{0.0 if abs(value) < 0.005 else value:.2f}"
        writer.writerow([f"{d:.2f}", fmt(j1), fmt(j2), "", ""])
    return out.getvalue()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pdf", type=Path, help="Use a local copy of the exact source PDF")
    parser.add_argument("--check", action="store_true", help="Compare with the checked-in CSV")
    args = parser.parse_args()
    if args.pdf:
        pdf = args.pdf.read_bytes()
    else:
        with urlopen(SOURCE, timeout=60) as response:
            pdf = response.read()
    digest = hashlib.sha256(pdf).hexdigest()
    if digest != SHA256:
        raise ValueError(f"Source SHA256 mismatch: {digest}")
    result = render_csv(pdf)
    if args.check:
        if OUTPUT.read_bytes() != result.encode("utf-8"):
            raise SystemExit("CSV differs from the reproduced result")
        print("CSV matches the source PDF")
    else:
        OUTPUT.write_bytes(result.encode("utf-8"))
        print(f"Wrote {OUTPUT}")


if __name__ == "__main__":
    main()
