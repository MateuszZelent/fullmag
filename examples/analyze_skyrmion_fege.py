"""Convert the FeGe study's two completed Zarr stages to an Analysis report."""

from __future__ import annotations

import argparse
import json
from pathlib import Path

import numpy as np
import zarr

from fullmag.analysis import SkyrmionFrame, SkyrmionReport, track_skyrmion
from fullmag.init.zarr_layouts import attrs_to_dict, read_structured_zarr_state


def _stages(root: Path) -> dict[str, Path]:
    stages = {}
    for path in root.glob("**/main.zarr/stages/*/manifest.json"):
        manifest = json.loads(path.read_text(encoding="utf-8"))
        name = manifest["stage_id"]
        if name not in ("pulse", "free"):
            continue
        if name in stages or manifest.get("complete") is not True:
            raise ValueError(f"Duplicate or incomplete {name} stage in {root}")
        stages[name] = path.parent
    if len(stages) != 2:
        raise ValueError(f"Expected completed pulse and free stages in {root}")
    owners = set()
    for stage in stages.values():
        folder = stage.parents[2]
        owners.add(folder.parent if folder.name.startswith("script-execution-") else folder)
    if len(owners) != 1:
        raise ValueError("The pulse and free stages belong to different runs")
    return stages


def _energies(stage: Path, times: np.ndarray) -> list[float | None]:
    if not (stage / "table").exists():
        return [None] * len(times)
    table = zarr.open_array(str(stage / "table"), mode="r")
    columns = [name.lower() for name in table.attrs["quantities"]]
    if "e_total" not in columns:
        return [None] * len(times)
    clock = np.asarray(table[:, columns.index("t")])
    if not np.all(np.isfinite(clock)) or np.any(np.diff(clock) <= 0):
        raise ValueError(f"Invalid energy time axis in {stage}")
    energy = table[:, columns.index("e_total")]
    result = []
    for time in times:
        matches = np.flatnonzero(np.isclose(clock, time, rtol=1e-12, atol=1e-19))
        result.append(float(energy[matches[0]]) if len(matches) == 1 else None)
    return result


def analyze(root: Path, layer: int | None = None, *, unwrap_x: bool = False) -> SkyrmionReport:
    """Optionally follow one down core moving less than half a period per saved frame."""
    stages = _stages(root)
    grids = []
    fields = []
    for name in ("pulse", "free"):
        stage = stages[name]
        array = zarr.open_array(str(stage / "fields/m"), mode="r")
        attrs = attrs_to_dict(array.attrs)
        # Continuous stage arrays can carry only the execution provenance.
        # The owning run's metadata then supplies the actual spatial layout.
        provenance = attrs.get("provenance") or {}
        if "grid_cells" not in attrs and "layout" not in provenance:
            for filename, key in (("metadata.json", "artifact_layout"), ("solver/m_final.json", "layout")):
                metadata = stage.parents[2] / filename
                if metadata.is_file():
                    with metadata.open(encoding="utf-8") as stream:
                        layout = json.load(stream).get(key)
                    if layout is not None:
                        attrs["provenance"] = {**provenance, "layout": layout}
                        break
        times = np.asarray(attrs["time_s"], dtype=float)
        if times.shape != (array.shape[0],) or len(times) < 2:
            raise ValueError(f"Missing field timestamps in {stage}")
        if not np.all(np.isfinite(times)) or np.any(np.diff(times) <= 0):
            raise ValueError(f"Expected increasing physical times in {stage}")
        initial = read_structured_zarr_state(
            array, array_attrs=attrs, store_attrs={}, sample=0, label=str(stage)
        )
        if initial.grid_shape is None or initial.grid_spacing is None:
            raise ValueError(f"Missing FDM grid in {stage}")
        grids.append((initial.grid_shape, initial.grid_spacing, initial.grid_origin))
        fields.append((array, attrs, times, _energies(stage, times)))
    if grids[0] != grids[1]:
        raise ValueError("The grid changed between pulse and free motion")
    (nx, ny, nz), spacing, _ = grids[0]
    if layer is None:
        layer = nz // 2
    if not 0 <= layer < nz:
        raise ValueError(f"Expected layer in [0, {nz})")

    shifts = []

    def frames():
        origin = fields[0][2][0]
        if not np.isclose(fields[0][2][-1] - origin, 5e-9, rtol=1e-6, atol=1e-18):
            raise ValueError("The pulse must include both endpoints of the 5 ns drive")
        switch = None
        for index, (array, attrs, times, energies) in enumerate(fields):
            # Some writers restart the free-stage clock at zero.
            start = origin
            if index and abs(times[0]) < 1e-18:
                start = -5e-9
            for sample, (time, energy) in enumerate(zip(times, energies)):
                elapsed = float(time - start)
                state = read_structured_zarr_state(
                    array, array_attrs=attrs, store_attrs={}, sample=sample, label=array.path
                )
                plane = state.values.reshape(nz, ny, nx, 3)[layer]
                if not index and sample == len(times) - 1:
                    switch = plane.copy()
                if index and sample == 0:
                    if abs(elapsed - 5e-9) > 1e-18:
                        raise ValueError("Missing switch-off frame at the start of free motion")
                    if switch is None or not np.allclose(plane, switch, rtol=0, atol=1e-6):
                        raise ValueError("Inconsistent magnetization at switch-off")
                    continue
                # Place the cut opposite the down core. Repeat column zero to
                # integrate exactly one copy of every periodic plaquette.
                if unwrap_x:
                    shift = nx // 2 - int(np.argmin(plane[..., 2]) % nx)
                    plane = np.roll(plane, shift, axis=1)
                    shifts.append(shift)
                    plane = np.concatenate((plane, plane[:, :1]), axis=1)
                if np.any(plane[:, (0, -2 if unwrap_x else -1), 2] < 0):
                    raise ValueError(f"Reversed magnetization at the periodic seam at {elapsed} s")
                yield SkyrmionFrame(elapsed, plane, energy)

    report = track_skyrmion(frames(), cell_size_m=spacing[:2], layer=layer, source=root.name)
    if unwrap_x:
        period = nx * spacing[0]
        previous = None
        for row, shift in zip(report["samples"], shifts, strict=True):
            if row["x_m"] is None:
                raise ValueError(f"Cannot unwrap an unresolved core at {row['time_s']} s")
            x = (row["x_m"] - shift * spacing[0]) % period
            if previous is not None:
                old_x, old_time = previous
                delta = (x - old_x + period / 2) % period - period / 2
                if np.isclose(abs(delta), period / 2, rtol=1e-8, atol=0):
                    raise ValueError("Ambiguous displacement of half a period")
                x = old_x + delta
                row["vx_m_s"] = delta / (row["time_s"] - old_time)
            row["x_m"] = x
            previous = (x, row["time_s"])
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("result", type=Path)
    parser.add_argument("--layer", type=int, help="zero-based z index (default: middle plane)")
    parser.add_argument("--unwrap-x", action="store_true",
                        help="periodic x, one down core, travel < half a period per saved frame")
    args = parser.parse_args()
    report = analyze(args.result, args.layer, unwrap_x=args.unwrap_x)
    suffix = "" if args.layer is None else f".layer-{args.layer}"
    if args.unwrap_x:
        suffix += ".unwrapped"
    output = args.result.with_suffix(f"{suffix}.skyrmion.json")
    output.write_text(json.dumps(report, allow_nan=False, indent=2) + "\n", encoding="utf-8")
    print(output)
