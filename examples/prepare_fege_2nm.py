"""Generate independent full-length FeGe trials using the Song spin velocity.

Each trial uses the same physical cell centres for every defect size. Unknown
site positions are a hard-core random model, not coordinates from the authors.
"""

from __future__ import annotations

import argparse
import itertools
from pathlib import Path
import random

from prepare_fege_validation import render


NX, NY, NZ = 500, 50, 75
CURRENTS = (9.5, 38., 57.)
SHELLS = (0, 1, 2)
STRENGTHS = (20000, 200000)


def centres(seed: int) -> list[tuple[int, int, int]]:
    """Sequential Poisson disk rejection in 3D with a 15 nm periodic exclusion."""
    rng = random.Random(seed)
    result = []
    for _ in range(100_000):
        # Reserve one cell at each open surface even in the single-site control.
        x = rng.randrange(NX)
        y = rng.randrange(1, NY - 1)
        z = rng.randrange(1, NZ - 1)
        if all(4*(min(abs(x-a), NX-abs(x-a))**2 + (y-b)**2 + (z-c)**2) >= 225
               for a, b, c in result):
            result.append((x, y, z))
            if len(result) == 1000:
                return result
    raise RuntimeError("Could not place 1000 defects")


def indices(points, shell: int, shift: int = 0) -> list[int]:
    """Integer sphere shells with 1, 7 or 19 cells per centre, x-fastest."""
    if shell not in SHELLS:
        raise ValueError("Unsupported shell")
    offsets = [(i, j, k) for i, j, k in itertools.product(range(-1, 2), repeat=3)
               if i*i + j*j + k*k <= shell]
    cells = set()
    for x, y, z in points:
        if not (0 <= x < NX and 0 <= y < NY and 0 <= z < NZ):
            raise ValueError("Invalid centre")
        for i, j, k in offsets:
            if not (0 <= y+j < NY and 0 <= z+k < NZ):
                raise ValueError("Defect touches an open boundary")
            index = ((z+k)*NY + y+j)*NX + (x+i+shift) % NX
            if index in cells:
                raise ValueError("Overlapping defects")
            cells.add(index)
    return sorted(cells)


def prepare(root: Path, *, current_ga: float, seed: int, shell: int, k: int, shift: int = 0,
            probe: bool = False, end_ns: int | None = None, relax_steps: int = 2_000_000) -> Path:
    if type(relax_steps) is not int or relax_steps <= 0:
        raise ValueError("relax_steps must be a positive integer")
    if current_ga not in CURRENTS or k not in STRENGTHS:
        raise ValueError("Choose one of the published current and anisotropy values")
    name = f"j{round(current_ga*10)}_map{seed}_r{shell}_k{k}_x{shift % NX}"
    if end_ns is not None and probe:
        raise ValueError("A probe has a fixed duration")
    default_end = 125 if current_ga == 57 else 150
    if end_ns is None:
        end_ns = default_end
    elif type(end_ns) is not int or not 5 < end_ns <= default_end or end_ns % 5:
        raise ValueError(f"end_ns must be a multiple of 5 from 10 to {default_end}")
    elif end_ns != default_end:
        name += f"_t{end_ns}"
    if relax_steps != 2_000_000:
        name += f"_relax{relax_steps}"
    if probe:
        name += "_probe"
    cells = indices(centres(seed), shell, shift)
    # render(song=True) changes degree only. P stays 0.7 and the physical J is unchanged.
    source = render(name, length_nm=1000, cell_nm=2, current=current_ga*1e9,
                    field=0.15, song=True, relax_steps=relax_steps, probe=probe,
                    end_ns=end_ns)
    pinning = f"""
# +K*mz**2 in Song corresponds to -Ku1*mz**2 with Ku1 = -K.
track.Ku1 = 0.0
track.anisU = (0.0, 0.0, 1.0)
pinning = [0.0] * {NX*NY*NZ}
for site in {cells!r}:
    pinning[site] = {-float(k)!r}
track.set_material_field("Ku1", fm.fields.sampled(
    asset_id="fege_pins", component_count=1, location="cell",
    unit="J/m^3", values=pinning,
))
"""
    if source.count("# Positive bulk") != 1:
        raise ValueError("Check the geometry block in the template")
    source = source.replace("# Positive bulk", pinning + "\n# Positive bulk")
    script = root / name / (name + ".py")
    script.parent.mkdir(parents=True, exist_ok=False)
    script.write_bytes(source.encode("utf-8"))
    return script


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).parent / "fege_gpu2")
    parser.add_argument("--current-ga", type=float, choices=CURRENTS, required=True)
    parser.add_argument("--seed", type=int, required=True)
    parser.add_argument("--shell", type=int, choices=SHELLS, required=True)
    parser.add_argument("--k", type=int, choices=STRENGTHS, required=True)
    parser.add_argument("--shift", type=int, default=0, help="Offset in cells along x")
    parser.add_argument("--probe", action="store_true", help="Two 10 fs steps after relaxation")
    parser.add_argument("--end-ns", type=int, help="Stop at an earlier saved frame, including the 5 ns pulse")
    parser.add_argument("--relax-steps", type=int, default=2_000_000,
                        help="Set the zero-current step limit, keeping the 10 µT torque threshold")
    print(prepare(**vars(parser.parse_args())))
