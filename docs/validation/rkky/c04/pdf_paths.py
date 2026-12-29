"""Read painted PDF paths in page coordinates, preserving graphics state."""

from pypdf.generic import ContentStream

IDENT = (1.0, 0.0, 0.0, 1.0, 0.0, 0.0)


def multiply(c, m):
    a, b, d, e, f, g = c
    h, i, j, k, tx, n = m
    return (
        a * h + d * i,
        b * h + e * i,
        a * j + d * k,
        b * j + e * k,
        a * tx + d * n + f,
        b * tx + e * n + g,
    )


def point(m, x, y):
    a, b, c, d, e, f = m
    return (a * x + c * y + e, b * x + d * y + f)


def paths(page):
    mat = IDENT
    style = {}
    stack = []
    pts = []
    segs = []
    cur = None
    first = None
    for idx, (args, op) in enumerate(ContentStream(page.get_contents(), page.pdf).operations):
        if op == b"q":
            stack.append((mat, style.copy()))
        elif op == b"Q":
            mat, style = stack.pop()
        elif op == b"cm":
            mat = multiply(mat, tuple(map(float, args)))
        elif op in (b"G", b"g", b"RG", b"rg", b"K", b"k", b"w", b"d", b"SC", b"sc", b"SCN", b"scn"):
            style[op.decode()] = str(args)
        elif op == b"m":
            cur = first = point(mat, *map(float, args))
            pts.append(cur)
            segs.append(("m", cur))
        elif op == b"l":
            cur = point(mat, *map(float, args))
            pts.append(cur)
            segs.append(("l", cur))
        elif op == b"c":
            a = list(map(float, args))
            p = tuple(point(mat, *a[i : i + 2]) for i in (0, 2, 4))
            pts.extend(p)
            cur = p[-1]
            segs.append(("c", p))
        elif op in (b"v", b"y"):
            a = list(map(float, args))
            p = tuple(point(mat, *a[i : i + 2]) for i in (0, 2))
            pts.extend(p)
            cur = p[-1]
            segs.append((op.decode(), p))
        elif op == b"h":
            if first is not None:
                segs.append(("h", first))
                cur = first
        elif op == b"re":
            x, y, w, h = map(float, args)
            p = [point(mat, *v) for v in ((x, y), (x + w, y), (x + w, y + h), (x, y + h))]
            pts.extend(p)
            segs.append(("re", tuple(p)))
            cur = p[0]
            first = p[0]
        elif op in (b"S", b"s", b"f", b"f*", b"F", b"B", b"B*", b"b", b"b*", b"n"):
            if pts and op != b"n":
                xs, ys = zip(*pts)
                yield dict(
                    index=idx,
                    paint=op.decode(),
                    bbox=(min(xs), min(ys), max(xs), max(ys)),
                    segments=segs,
                    style=style.copy(),
                )
            pts = []
            segs = []
            cur = None
            first = None
