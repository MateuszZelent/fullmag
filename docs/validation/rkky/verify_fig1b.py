"""Verify the 54 markers in ru-fig1b.csv against a local copy of the publisher PDF.

Usage: python verify_fig1b.py /path/to/Belmeguenai-PRB07.pdf (pypdf 6.3.0).
The DOI, repository link and meaning of the series are in README.md.
"""
import csv
import hashlib
from pathlib import Path
import sys

from pypdf import PdfReader
from pypdf.generic import ContentStream


PDF_HASH = "87041cbe4fb96bcc9c8f1de7a3d4b19796d8b447af596071122d6a80a08c6657"


def multiply(c, m):
    a, b, d, e, x, y = c
    f, g, h, i, u, v = m
    return (a*f+d*g, b*f+e*g, a*h+d*i, b*h+e*i, a*u+d*v+x, b*u+e*v+y)


def point(matrix, x, y):
    a, b, c, d, e, f = matrix
    return a*x+c*y+e, b*x+d*y+f


def read_paths(page):
    """Extract path bounds and horizontal caps in PDF points for this specific file."""
    matrix = (1., 0., 0., 1., 0., 0.)
    stack, vertices, shapes, lines = [], [], [], []
    current = None
    for i, (args, op) in enumerate(ContentStream(page.get_contents(), page.pdf).operations):
        coords = list(map(float, args)) if op in (b"cm", b"m", b"l", b"c", b"re") else []
        if op == b"q":
            stack.append(matrix)
        elif op == b"Q":
            matrix = stack.pop()
        elif op == b"cm":
            matrix = multiply(matrix, coords)
        elif op in (b"m", b"l"):
            target = point(matrix, *coords)
            if op == b"l" and current is not None:
                lines.append((i, current, target))
            vertices.append(target)
            current = target
        elif op == b"c":
            vertices.extend(point(matrix, *coords[j:j+2]) for j in (0, 2, 4))
            current = point(matrix, *coords[4:6])
        elif op == b"re":
            x, y, w, h = coords
            vertices.extend(point(matrix, *p) for p in ((x, y), (x+w, y), (x+w, y+h), (x, y+h)))
        elif op in (b"S", b"s", b"f", b"f*", b"F", b"B", b"b", b"n"):
            if vertices:
                xs, ys = zip(*vertices)
                shapes.append((i, op, min(xs), min(ys), max(xs), max(ys)))
            vertices = []
            current = None
    return shapes, lines


def markers(shapes, lines):
    # Fig. 1(b) ticks at 0/4 angstroms (ops 1118/1122) and 0/300 microJ/m²
    # (1162/1168) after applying the cm transformation at op 1110.
    x0, x4 = 390.877 * 0.932729, 415.744 * 0.932729
    z0, z300 = 438.922 * 1.072122, 463.421 * 1.072122
    xscale, zscale = (x4-x0)/4, (z300-z0)/300
    for name, paint, first, last, start, end in (
        ("J1", b"f", 1286, 1676, 2432, 2656), ("J2", b"f*", 1725, 2297, 2657, 2868)
    ):
        caps = [((p[0]+q[0])/2, (p[1]+q[1])/2) for i, p, q in lines
                if start <= i <= end and abs(p[1]-q[1]) < 0.03 and 2.25 < abs(p[0]-q[0]) < 2.65]
        for i, op, left, bottom, right, top in shapes:
            if not (first <= i <= last and op == paint and 385 < left < 530 and 400 < bottom < 500
                    and 3.2 < right-left < 4.2 and 3.6 < top-bottom < 4.8):
                continue
            x, y = (left+right)/2, (bottom+top)/2
            ys = [v for u, v in caps if abs(u-x) < 0.18]
            low = round((min(ys)-z0)/zscale, 2) if ys else ""
            high = round((max(ys)-z0)/zscale, 2) if ys else ""
            yield [name, round((x-x0)/xscale, 4), round((y-z0)/zscale, 2), low, high,
                   round(x, 4), round(y, 4), i, len(ys)]


if __name__ == "__main__":
    path = Path(sys.argv[1])
    if hashlib.sha256(path.read_bytes()).hexdigest() != PDF_HASH:
        raise ValueError("Unexpected PDF revision")
    actual = [list(map(str, row)) for row in markers(*read_paths(PdfReader(path).pages[2]))]
    with Path(__file__).with_name("ru-fig1b.csv").open(encoding="utf-8") as handle:
        expected = list(csv.reader(handle))[1:]
    if len(actual) != 54 or actual != expected:
        raise ValueError("The PDF markers or the cap positions differ from the CSV")
    print("54 markers including error-bar caps verified")
