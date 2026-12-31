"""Replay the two-core tutorial from saved magnetization and export SI data."""

from __future__ import annotations

import argparse
import csv
import math
from pathlib import Path

from fullmag.analysis.textures import TextureConfigV1, open_texture_source, track_textures


def measure(store: Path) -> list[tuple]:
    frames = open_texture_source(
        store, stage_id="drive_opposing", object_id="nanotrack", plane="xy", layer=0
    )
    result = track_textures(
        frames, config=TextureConfigV1(texture_family="skyrmion", max_cores=2)
    )
    if not result.complete or result.gaps or len(result.track_ids()) != 2:
        raise ValueError("This tutorial requires two continuously tracked cores.")
    rows = []
    for track_id in result.track_ids():
        track = result.get_track(track_id)
        if len(track) != 17 or len({point.segment_id for point in track}) != 1:
            raise ValueError("Expected one continuous 17-sample segment per core.")
        for index, point in enumerate(track):
            if (point.quality != "ok" or point.unwrapped_m is None or point.q_local is None
                    or point.time_s is None or not math.isclose(
                        point.time_s, index * 20e-12, abs_tol=1e-20, rel_tol=0.0
                    )):
                raise ValueError(f"Check frame {index} of {track_id} before interpreting motion.")
            x, y = point.unwrapped_m
            if not all(math.isfinite(v) for v in (x, y, point.q_local)):
                raise ValueError("Non-finite measurement.")
            rows.append((track_id, index, point.time_s, x, y, point.q_local))
        first, last = track[0].unwrapped_m, track[-1].unwrapped_m
        print(f"{track_id}   x = {first[0]*1e9:.4f} to {last[0]*1e9:.4f} nm   "
              f"y = {first[1]*1e9:.4f} to {last[1]*1e9:.4f} nm")
    return rows


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("store", type=Path, help="The tutorial's Zarr directory or Zarr ZIP")
    parser.add_argument("--csv", type=Path, help="Create a new CSV with positions and local charge")
    args = parser.parse_args()
    rows = measure(args.store)
    if args.csv:
        with args.csv.open("x", encoding="utf-8", newline="") as output:
            writer = csv.writer(output)
            writer.writerow(("track_id", "frame", "time_s", "x_m", "y_m", "Q"))
            writer.writerows(rows)


if __name__ == "__main__":
    main()
