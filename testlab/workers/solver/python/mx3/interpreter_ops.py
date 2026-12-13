"""Builtin call, method dispatchers, and OVF/CSV asset helpers for MuMax3 interpreter."""

from __future__ import annotations

from pathlib import Path
import re
from typing import Any, Callable

from .ast_nodes import Expr, Ident, MethodCallExpr, Mx3InterpretError
from .interpreter_assets import (
    eval_csv_points,
    load_csv_datafile,
    parse_ovf_header,
    read_bounded_text,
    resolve_contained_asset_path,
)
from .interpreter_state import (
    _CONFIG_CONSTRUCTOR_NAMES,
    _DEFERRED_CAPABLE_LVALUES,
    _SCALAR_EXCITATIONS,
    _SHAPE_CONSTRUCTOR_NAMES,
    _VECTOR_EXCITATIONS,
    AbsorbingBoundaryDef,
    ExchangeCouplingDef,
    FieldAddTerm,
    RegionDef,
    UnsupportedItem,
)
from .stdlib import safe_int
from .values import (
    Mx3Callable,
    Mx3Chunking,
    Mx3Config,
    Mx3InputArray,
    Mx3Shape,
    Mx3Slice,
    Mx3Vector,
    SymbolicRuntimeValue,
)


def _smooth_7_down(n: int) -> int:
    if n <= 1:
        return max(1, n)
    best = 1
    p2 = 1
    while p2 <= n:
        p3 = p2
        while p3 <= n:
            p5 = p3
            while p5 <= n:
                p7 = p5
                while p7 <= n:
                    if p7 > best:
                        best = p7
                    p7 *= 7
                p5 *= 5
            p3 *= 3
        p2 *= 2
    return best


class _InterpreterOpsMixin:
    """Builtin engine call, shape/config constructor, and method dispatchers."""

    _CI_METHOD_CACHE: dict[type[Any], dict[str, str]] = {}

    def _record_mesh_update(self, line: int, kind: str) -> None:
        if self.state.grid_size is None or self.state.cell_size is None:
            return
        entry = {
            "line": line,
            "kind": kind,
            "grid_size": self.state.grid_size,
            "cell_size": self.state.cell_size,
            "pbc": self.state.pbc,
        }
        if not self.state.mesh_history:
            self.state.mesh_history.append(entry)
            return
        prev = self.state.mesh_history[-1]
        grid_or_cell_changed = (
            prev["grid_size"] != self.state.grid_size
            or prev["cell_size"] != self.state.cell_size
        )
        if self.state.stages and (grid_or_cell_changed or prev["pbc"] != self.state.pbc):
            self.state.mesh_history.append(entry)
            self.state.remesh_detected = True
        elif not self.state.stages and grid_or_cell_changed and not kind.startswith("compat_"):
            self.state.mesh_history.append(entry)
            self.state.remesh_detected = True
        elif not self.state.stages:
            self.state.mesh_history[-1] = entry

    def _get_compat_mesh(self, key: str) -> Any:
        axis_idx = {"x": 0, "y": 1, "z": 2}[key[-1]]
        prefix = key[:-1]
        gs = self.state.grid_size or (0, 0, 0)
        cs = self.state.cell_size or (0.0, 0.0, 0.0)
        pbc = self.state.pbc
        if prefix == "n":
            return self.state.compat_mesh.get(key, gs[axis_idx])
        if prefix == "d":
            return self.state.compat_mesh.get(key, cs[axis_idx])
        if prefix == "t":
            return self.state.compat_mesh.get(key, gs[axis_idx] * cs[axis_idx])
        if prefix == "pbc":
            return self.state.compat_mesh.get(key, pbc[axis_idx])
        return 0

    def _set_compat_mesh(self, key: str, value: Any, line: int) -> None:
        axis_char = key[-1]
        axis_idx = {"x": 0, "y": 1, "z": 2}[axis_char]
        prefix = key[:-1]
        cm = self.state.compat_mesh
        if prefix in {"n", "pbc"}:
            cm[key] = safe_int(value)
        else:
            cm[key] = float(value)

        if prefix == "pbc":
            pbc_list = list(self.state.pbc)
            pbc_list[axis_idx] = cm[key]
            self.state.pbc = (pbc_list[0], pbc_list[1], pbc_list[2])
            return

        nk = f"n{axis_char}"
        dk = f"d{axis_char}"
        tk = f"t{axis_char}"
        has_n = nk in cm and cm[nk] > 0
        has_d = dk in cm and cm[dk] > 0
        has_t = tk in cm and cm[tk] > 0
        if has_n and has_d and prefix in {"n", "d"}:
            cm[tk] = cm[nk] * cm[dk]
        elif has_n and has_t and prefix in {"n", "t"}:
            cm[dk] = cm[tk] / cm[nk]
        elif has_d and has_t and prefix in {"d", "t"}:
            cm[nk] = max(1, round(cm[tk] / cm[dk]))

        if all(f"n{ax}" in cm and cm[f"n{ax}"] > 0 for ax in "xyz"):
            self.state.grid_size = (cm["nx"], cm["ny"], cm["nz"])
        if all(f"d{ax}" in cm and cm[f"d{ax}"] > 0 for ax in "xyz"):
            self.state.cell_size = (cm["dx"], cm["dy"], cm["dz"])
        self._record_mesh_update(line, f"compat_{key}")

    def _dispatch_engine_call(
        self,
        key: str,
        raw_name: str,
        arg_nodes: tuple[Expr, ...],
        line: int,
        *,
        deferred: bool,
    ) -> Any:
        if key == "vector":
            args = [self.eval_expr(a, deferred=deferred) for a in arg_nodes]
            if len(args) != 3:
                raise Mx3InterpretError("Vector requires 3 arguments", line=line)
            return Mx3Vector(args[0], args[1], args[2])

        if key in _SHAPE_CONSTRUCTOR_NAMES:
            return self._build_shape(key, arg_nodes, line)

        if key in _CONFIG_CONSTRUCTOR_NAMES:
            return self._build_config(key, arg_nodes, line)

        if key == "runwhile":
            cond = self.eval_expr(arg_nodes[0], deferred=True) if arg_nodes else True
            self._snapshot_stage("run_while", line, run_while_cond=cond)
            self.state.unsupported.append(
                UnsupportedItem(
                    line=line,
                    text="RunWhile(...)",
                    symbol="RunWhile",
                    reason="dynamic RunWhile(cond) predicate has no direct stage equivalent in Fullmag script-capture mode",
                    status="partial",
                )
            )
            return None

        if key == "tableaddvar":
            if len(arg_nodes) >= 3:
                expr_val = self.eval_expr(arg_nodes[0], deferred=True)
                vname = str(self.eval_expr(arg_nodes[1]))
                vunit = str(self.eval_expr(arg_nodes[2]))
                self.state.table_add_vars.append((repr(expr_val), vname, vunit, line))
                self.state.unsupported.append(
                    UnsupportedItem(
                        line=line,
                        text=f"TableAddVar(..., {vname!r}, {vunit!r})",
                        symbol="TableAddVar",
                        reason="custom script variable columns in TableAddVar are not supported by Fullmag table_autosave",
                        status="unsupported",
                    )
                )
            return None

        args = [self.eval_expr(a, deferred=False) for a in arg_nodes]
        return self._dispatch_concrete_engine_call(key, raw_name, args, line)

    def _build_shape(self, key: str, arg_nodes: tuple[Expr, ...], line: int) -> Mx3Shape:
        canon, expected = _SHAPE_CONSTRUCTOR_NAMES[key]
        args = [self.eval_expr(a, deferred=False) for a in arg_nodes]
        if len(args) != expected:
            raise Mx3InterpretError(f"{canon} expects {expected} argument(s), got {len(args)}", line=line)

        if canon in {"Cuboid", "Cylinder", "Ellipsoid", "Cone", "Superball", "Rect", "Ellipse", "XRange", "YRange", "ZRange", "Wave", "SinWaveguide", "SinWaveguide2", "ArchWaveguide", "Diamond", "Squircle"}:
            return Mx3Shape(canon, args=tuple(float(v) for v in args))
        if canon in {"Square", "Circle", "EqTriangle", "Hexagon"}:
            return Mx3Shape(canon, args=(float(args[0]),))
        if canon == "RTriangle":
            return Mx3Shape(canon, args=(float(args[0]), float(args[1])))
        if canon == "Triangle":
            return Mx3Shape(canon, args=tuple(float(v) for v in args))
        if canon == "Universe":
            return Mx3Shape("Universe")
        if canon == "Layer":
            idx = safe_int(args[0])
            nz = self.state.grid_size[2] if self.state.grid_size else None
            cz = self.state.cell_size[2] if self.state.cell_size else None
            if nz is not None and cz is not None:
                z0 = (-0.5 * nz + idx) * cz
                z1 = (-0.5 * nz + idx + 1) * cz
                return Mx3Shape("Layer", args=(idx, z0, z1))
            return Mx3Shape("Layer", args=(idx,))
        if canon == "Layers":
            a, b = safe_int(args[0]), safe_int(args[1])
            nz = self.state.grid_size[2] if self.state.grid_size else None
            cz = self.state.cell_size[2] if self.state.cell_size else None
            if nz is not None and cz is not None:
                z0 = (-0.5 * nz + a) * cz
                z1 = (-0.5 * nz + b) * cz
                return Mx3Shape("Layers", args=(a, b, z0, z1))
            return Mx3Shape("Layers", args=(a, b))
        if canon == "Cell":
            ix, iy, iz = safe_int(args[0]), safe_int(args[1]), safe_int(args[2])
            if self.state.grid_size and self.state.cell_size:
                nx, ny, nz = self.state.grid_size
                cx, cy, cz = self.state.cell_size
                bounds = (
                    (-0.5 * nx + ix) * cx,
                    (-0.5 * nx + ix + 1) * cx,
                    (-0.5 * ny + iy) * cy,
                    (-0.5 * ny + iy + 1) * cy,
                    (-0.5 * nz + iz) * cz,
                    (-0.5 * nz + iz + 1) * cz,
                )
                return Mx3Shape("Cell", args=(ix, iy, iz, *bounds))
            return Mx3Shape("Cell", args=(ix, iy, iz))
        if canon in {"Line", "Line2D"}:
            return Mx3Shape(canon, args=tuple(float(v) for v in args[:-1]) + (str(args[-1]),))
        if canon == "VoxelShape":
            return Mx3Shape("VoxelShape", args=(args[0], float(args[1]), float(args[2]), float(args[3])))
        return Mx3Shape(canon, args=tuple(args))

    def _build_config(self, key: str, arg_nodes: tuple[Expr, ...], line: int) -> Mx3Config:
        canon, expected = _CONFIG_CONSTRUCTOR_NAMES[key]
        args = [self.eval_expr(a, deferred=False) for a in arg_nodes]
        if len(args) != expected:
            raise Mx3InterpretError(f"{canon} expects {expected} argument(s), got {len(args)}", line=line)
        if canon == "Conical":
            q = args[0].as_float_tuple() if isinstance(args[0], Mx3Vector) else (0.0, 0.0, 0.0)
            a = args[1].as_float_tuple() if isinstance(args[1], Mx3Vector) else (0.0, 0.0, 1.0)
            return Mx3Config(canon, args=(q, a, float(args[2])))
        if canon == "Helical":
            q = args[0].as_float_tuple() if isinstance(args[0], Mx3Vector) else (0.0, 0.0, 0.0)
            return Mx3Config(canon, args=(q,))
        if canon in {"RandomMagSeed", "Vortex", "Antivortex", "BlochSkyrmion", "NeelSkyrmion", "Radial"}:
            return Mx3Config(canon, args=tuple(safe_int(v) for v in args))
        if canon == "VortexWall":
            return Mx3Config(canon, args=(float(args[0]), float(args[1]), safe_int(args[2]), safe_int(args[3])))
        return Mx3Config(canon, args=tuple(float(v) for v in args))

    def _dispatch_concrete_engine_call(
        self, key: str, raw_name: str, args: list[Any], line: int
    ) -> Any:
        # Mesh / grid / PBC / geometry
        if key == "setgridsize":
            nx, ny, nz = (safe_int(args[0]), safe_int(args[1]), safe_int(args[2]))
            self.state.grid_size = (nx, ny, nz)
            self._record_mesh_update(line, "SetGridSize")
            self.state.supported_statements.append(f"L{line}: SetGridSize({nx}, {ny}, {nz})")
            return None
        if key == "setcellsize":
            cx, cy, cz = (float(args[0]), float(args[1]), float(args[2]))
            self.state.cell_size = (cx, cy, cz)
            self._record_mesh_update(line, "SetCellSize")
            self.state.supported_statements.append(f"L{line}: SetCellSize({cx}, {cy}, {cz})")
            return None
        if key == "setmesh":
            nx, ny, nz = (safe_int(args[0]), safe_int(args[1]), safe_int(args[2]))
            cx, cy, cz = (float(args[3]), float(args[4]), float(args[5]))
            px, py, pz = (safe_int(args[6]), safe_int(args[7]), safe_int(args[8]))
            self.state.grid_size = (nx, ny, nz)
            self.state.cell_size = (cx, cy, cz)
            self.state.pbc = (px, py, pz)
            self._record_mesh_update(line, "SetMesh")
            self.state.supported_statements.append(f"L{line}: SetMesh({nx}, {ny}, {nz}, ...)")
            return None
        if key == "setpbc":
            px, py, pz = (safe_int(args[0]), safe_int(args[1]), safe_int(args[2]))
            self.state.pbc = (px, py, pz)
            self._record_mesh_update(line, "SetPBC")
            self.state.supported_statements.append(f"L{line}: SetPBC({px}, {py}, {pz})")
            return None
        if key == "settotalsize":
            tx, ty, tz = (float(args[0]), float(args[1]), float(args[2]))
            if self.state.grid_size:
                nx, ny, nz = self.state.grid_size
                self.state.cell_size = (tx / nx, ty / ny, tz / nz)
                self._record_mesh_update(line, "SetTotalSize")
            self.state.supported_statements.append(f"L{line}: SetTotalSize({tx}, {ty}, {tz})")
            return None
        if key == "smoothmesh":
            sx, sy, sz = (bool(args[0]), bool(args[1]), bool(args[2]))
            if self.state.grid_size:
                nx, ny, nz = self.state.grid_size
                nnx = _smooth_7_down(nx) if sx else nx
                nny = _smooth_7_down(ny) if sy else ny
                nnz = _smooth_7_down(nz) if sz else nz
                if self.state.cell_size:
                    cx, cy, cz = self.state.cell_size
                    self.state.cell_size = ((nx * cx) / nnx, (ny * cy) / nny, (nz * cz) / nnz)
                self.state.grid_size = (nnx, nny, nnz)
                self._record_mesh_update(line, "SmoothMesh")
            self.state.supported_statements.append(f"L{line}: SmoothMesh({sx}, {sy}, {sz})")
            return None
        if key == "ext_initgeomfromovf":
            fname = str(args[0])
            ovf_path, asset_err, is_sec = resolve_contained_asset_path(self.state.source_path, fname)
            if is_sec:
                self.state.unsupported.append(
                    UnsupportedItem(
                        line=line,
                        text=f"ext_InitGeomFromOVF({fname!r})",
                        symbol="ext_InitGeomFromOVF",
                        reason=asset_err or "invalid external OVF asset path",
                        status="unsupported",
                    )
                )
                self.state.blockers.append(asset_err or f"ext_InitGeomFromOVF({fname!r}) blocked")
                return None
            self.state.ovf_geom_path = ovf_path.as_posix() if ovf_path is not None else fname
            if ovf_path is not None:
                parsed = parse_ovf_header(ovf_path)
                if parsed is not None:
                    self.state.grid_size, self.state.cell_size = parsed
                    self._record_mesh_update(line, "ext_InitGeomFromOVF")
            self.state.unsupported.append(
                UnsupportedItem(
                    line=line,
                    text=f"ext_InitGeomFromOVF({fname!r})",
                    symbol="ext_InitGeomFromOVF",
                    reason="OVF voxel geometry import does not construct a Fullmag CSG solid; mesh dimensions extracted if file present",
                    status="partial",
                )
            )
            return None
        if key == "setgeom":
            shape = args[0]
            if not isinstance(shape, Mx3Shape):
                raise Mx3InterpretError("SetGeom expects a Shape", line=line)
            self.state.geom_shape = shape
            self.state.supported_statements.append(f"L{line}: SetGeom({shape.kind})")
            return None
        if key == "defregion":
            rid = safe_int(args[0])
            shape = args[1]
            if not isinstance(shape, Mx3Shape):
                raise Mx3InterpretError("DefRegion expects a Shape", line=line)
            existing = self.state.regions.get(rid)
            params = dict(existing.params) if existing else {}
            texture = existing.texture if existing else None
            cells = list(existing.cells) if existing else []
            self.state.regions[rid] = RegionDef(
                rid, shape, line, params=params, texture=texture, cells=cells, has_geometry=True
            )
            self.state.region_paint_ops.append((rid, shape, line))
            self.state.supported_statements.append(f"L{line}: DefRegion({rid}, {shape.kind})")
            return None
        if key == "defregioncell":
            rid = safe_int(args[0])
            ix, iy, iz = safe_int(args[1]), safe_int(args[2]), safe_int(args[3])
            reg = self.state.regions.get(rid)
            cshape = Mx3Shape("Cell", (ix, iy, iz))
            if reg is None:
                reg = RegionDef(rid, cshape, line, has_geometry=True)
                self.state.regions[rid] = reg
            else:
                reg.has_geometry = True
            reg.cells.append((ix, iy, iz))
            self.state.region_paint_ops.append((rid, cshape, line))
            self.state.unsupported.append(
                UnsupportedItem(
                    line=line,
                    text=f"DefRegionCell({rid}, {ix}, {iy}, {iz})",
                    symbol="DefRegionCell",
                    reason="per-cell DefRegionCell has no direct compact Fullmag ObjectRegion equivalent",
                    status="partial",
                )
            )
            return None
        if key == "redefregion":
            r_old, r_new = safe_int(args[0]), safe_int(args[1])
            self.state.redef_regions.append((r_old, r_new, line))
            self.state.unsupported.append(
                UnsupportedItem(
                    line=line,
                    text=f"RedefRegion({r_old}, {r_new})",
                    symbol="RedefRegion",
                    reason="runtime RedefRegion remapping is not supported by Fullmag ObjectRegion",
                    status="unsupported",
                )
            )
            return None
        if key == "shapefromregion":
            rid = safe_int(args[0])
            reg = self.state.regions.get(rid)
            return reg.shape if reg is not None else Mx3Shape("ShapeFromRegion", args=(rid,))
        if key == "regionfromcoordinate":
            return self._region_at(safe_int(args[0]), safe_int(args[1]), safe_int(args[2]))
        if key == "index2coord":
            return self._index2coord(safe_int(args[0]), safe_int(args[1]), safe_int(args[2]))
        if key == "cellindices":
            nx, ny, nz = self.state.grid_size or (1, 1, 1)
            sl = Mx3Slice(3, (nx, ny, nz), is_mask=True)
            if nx * ny * nz <= 262_144:
                for iz in range(nz):
                    for iy in range(ny):
                        for ix in range(nx):
                            sl.Set(0, ix, iy, iz, float(ix))
                            sl.Set(1, ix, iy, iz, float(iy))
                            sl.Set(2, ix, iy, iz, float(iz))
            return sl

        # Slices / files / arrays
        if key == "newslice":
            return Mx3Slice(safe_int(args[0]), (safe_int(args[1]), safe_int(args[2]), safe_int(args[3])))
        if key == "newscalarmask":
            return Mx3Slice(1, (safe_int(args[0]), safe_int(args[1]), safe_int(args[2])), is_mask=True)
        if key == "newvectormask":
            return Mx3Slice(3, (safe_int(args[0]), safe_int(args[1]), safe_int(args[2])), is_mask=True)
        if key in {"loadfile", "loadovffile"}:
            fname = str(args[0])
            size = self.state.grid_size or (1, 1, 1)
            asset_path, asset_err, is_sec = resolve_contained_asset_path(self.state.source_path, fname)
            if is_sec:
                self.state.unsupported.append(
                    UnsupportedItem(
                        line=line,
                        text=f"{raw_name}({fname!r})",
                        symbol=raw_name,
                        reason=asset_err or "invalid external OVF asset path",
                        status="unsupported",
                    )
                )
                self.state.blockers.append(asset_err or f"{raw_name}({fname!r}) blocked")
                return Mx3Slice(3, size, is_mask=True, load_path=None)
            resolved_str = asset_path.as_posix() if asset_path is not None else fname
            return Mx3Slice(3, size, is_mask=True, load_path=resolved_str)
        if key == "functionfromdatafile":
            if len(args) != 4:
                raise Mx3InterpretError(
                    f"FunctionFromDatafile expects 4 arguments (filename, xcol, ycol, method), got {len(args)}",
                    line=line,
                )
            fname, xcol, ycol, method = str(args[0]), safe_int(args[1]), safe_int(args[2]), str(args[3])
            csv_path, asset_err, is_sec = resolve_contained_asset_path(self.state.source_path, fname)
            if is_sec:
                self.state.unsupported.append(
                    UnsupportedItem(
                        line=line,
                        text=f"FunctionFromDatafile({fname!r}, {xcol}, {ycol}, {method!r})",
                        symbol="FunctionFromDatafile",
                        reason=asset_err or "invalid external CSV asset path",
                        status="unsupported",
                    )
                )
                self.state.blockers.append(asset_err or f"FunctionFromDatafile({fname!r}) blocked")
            pts = load_csv_datafile(csv_path, xcol, ycol) if csv_path is not None else []
            return Mx3Callable(
                kind="datafile",
                fn=lambda x: eval_csv_points(pts, method, float(x)),
                metadata={"path": fname, "xcol": xcol, "ycol": ycol, "method": method, "points": pts},
            )
        if key == "ext_allregionshapes":
            regions_snapshot = dict(self.state.regions)
            return Mx3Callable(
                kind="all_region_shapes",
                fn=lambda rid: regions_snapshot[safe_int(rid)].shape if safe_int(rid) in regions_snapshot else Mx3Shape("ShapeFromRegion", args=(safe_int(rid),)),
                metadata={"region_ids": sorted(regions_snapshot)},
            )
        if key == "readarrayfromfile":
            fname = str(args[0])
            fpath, asset_err, is_sec = resolve_contained_asset_path(self.state.source_path, fname)
            vals: tuple[float, ...] = ()
            if is_sec:
                self.state.unsupported.append(
                    UnsupportedItem(
                        line=line,
                        text=f"readArrayFromFile({fname!r})",
                        symbol="readArrayFromFile",
                        reason=asset_err or "invalid external array asset path",
                        status="unsupported",
                    )
                )
                self.state.blockers.append(asset_err or f"readArrayFromFile({fname!r}) blocked")
            elif fpath is not None:
                raw_txt = read_bounded_text(fpath)
                vals = tuple(float(tok) for tok in re.split(r"[\s,;]+", raw_txt.strip()) if tok)
            elif asset_err:
                self.state.unsupported.append(
                    UnsupportedItem(
                        line=line,
                        text=f"readArrayFromFile({fname!r})",
                        symbol="readArrayFromFile",
                        reason=asset_err,
                        status="partial",
                    )
                )
            return Mx3InputArray(vals)
        if key == "readarrayfromstring":
            raw_txt = str(args[0])
            vals = tuple(float(tok) for tok in re.split(r"[\s,;]+", raw_txt.strip()) if tok)
            return Mx3InputArray(vals)

        # Solvers & stages
        if key == "setsolver":
            sid = safe_int(args[0])
            self.state.solver_id = sid
            self.state.solver_history.append((sid, line))
            self.state.supported_statements.append(f"L{line}: SetSolver({sid})")
            return None
        if key in {"relax", "minimize"}:
            self._snapshot_stage(key, line)
            self.state.supported_statements.append(f"L{line}: {raw_name}()")
            wc_key = "relaxwallclocktime" if key == "relax" else "minimizewallclocktime"
            return float(self.state.globals_map.get(wc_key, -1.0)) <= 0.0
        if key in {"run", "runwithoutprecession"}:
            dur = float(args[0])
            start_t = self.state.current_time_s
            self.state.current_time_s += dur
            self.state.globals_map["t"] = self.state.current_time_s
            self._snapshot_stage(key, line, duration_s=dur, start_time_s=start_t)
            if key == "runwithoutprecession":
                self.state.unsupported.append(
                    UnsupportedItem(
                        line=line,
                        text=f"RunWithoutPrecession({dur})",
                        symbol="RunWithoutPrecession",
                        reason="RunWithoutPrecession does not have a dedicated stage toggle in Fullmag",
                        status="partial",
                    )
                )
            else:
                self.state.supported_statements.append(f"L{line}: Run({dur})")
            return None
        if key == "steps":
            n = safe_int(args[0])
            start_t = self.state.current_time_s
            fix_dt = float(self.state.globals_map.get("fixdt", 0.0))
            if fix_dt > 0:
                self.state.current_time_s += n * fix_dt
                self.state.globals_map["t"] = self.state.current_time_s
            self.state.globals_map["step"] = int(self.state.globals_map.get("step", 0)) + n
            self._snapshot_stage("steps", line, steps_count=n, start_time_s=start_t)
            self.state.supported_statements.append(f"L{line}: Steps({n})")
            return None

        # Thermal & couplings
        if key == "thermseed":
            self.state.therm_seed = safe_int(args[0])
            self.state.supported_statements.append(f"L{line}: ThermSeed({self.state.therm_seed})")
            return None
        if key in {"ext_scaleexchange", "ext_interexchange", "ext_scaledind", "ext_interdind"}:
            r1, r2, val = safe_int(args[0]), safe_int(args[1]), float(args[2])
            kind_map = {
                "ext_scaleexchange": "scale_exchange",
                "ext_interexchange": "inter_exchange",
                "ext_scaledind": "scale_dind",
                "ext_interdind": "inter_dind",
            }
            self.state.couplings.append(ExchangeCouplingDef(r1, r2, kind_map[key], val, line))
            if key in {"ext_scaledind", "ext_interdind"}:
                self.state.unsupported.append(
                    UnsupportedItem(
                        line=line,
                        text=f"{raw_name}({r1}, {r2}, {val})",
                        symbol=raw_name,
                        reason="inter-region DMI coupling scaling has no Fullmag StudyCouplings API",
                        status="unsupported",
                    )
                )
            else:
                self.state.supported_statements.append(f"L{line}: {raw_name}({r1}, {r2}, {val})")
            return None

        # Absorbing boundary fork functions
        if key in {"ext_setabsorbingboundary", "ext_setabsorbingboundaryadvanced"}:
            if key == "ext_setabsorbingboundary":
                width, max_a, direction, prof, param = float(args[0]), float(args[1]), str(args[2]), str(args[3]), float(args[4])
                ramp = None
            else:
                width, ramp, max_a, direction, prof, param = float(args[0]), float(args[1]), float(args[2]), str(args[3]), str(args[4]), float(args[5])
            self.state.absorbing_boundary = AbsorbingBoundaryDef(key, width, ramp, max_a, direction, prof, param, line)
            self.state.supported_statements.append(f"L{line}: {raw_name}(...)")
            return None
        if key == "ext_clearabsorbingboundary":
            self.state.absorbing_boundary = None
            self.state.supported_statements.append(f"L{line}: ext_ClearAbsorbingBoundary()")
            return None
        if key.startswith("ext_autoabsorbingboundary"):
            self.state.unsupported.append(
                UnsupportedItem(
                    line=line,
                    text=f"{raw_name}(...)",
                    symbol=raw_name,
                    reason="dispersion-based automatic ABC design requires manual total_width/profile conversion in Fullmag",
                    status="partial",
                )
            )
            return None

        # Outputs & table
        if key == "tableautosave":
            period = float(args[0])
            self.state.table_autosave_period = period if period > 0.0 else None
            self.state.supported_statements.append(f"L{line}: TableAutoSave({period})")
            return None
        if key in {"tableadd", "tableaddas"}:
            qname = self._describe_quantity(args[0])
            self.state.table_add.append((qname, line))
            self.state.supported_statements.append(f"L{line}: {raw_name}({qname})")
            return None
        if key == "tablesave":
            self._snapshot_stage("table_save", line)
            self.state.unsupported.append(
                UnsupportedItem(
                    line=line,
                    text="TableSave()",
                    symbol="TableSave",
                    reason="one-shot TableSave() has no Fullmag equivalent (use tableautosave)",
                    status="partial",
                )
            )
            return None
        if key in {"autosave", "autosaveovf", "autosaveas", "autosaveaschunk", "autosnapshot"}:
            qname = self._describe_quantity(args[0])
            period = float(args[2]) if key in {"autosaveas", "autosaveaschunk"} else float(args[1])
            target_list = self.state.auto_snapshots if key == "autosnapshot" else self.state.auto_saves
            if period == 0.0:
                target_list[:] = [entry for entry in target_list if entry[0] != qname]
            elif period > 0.0:
                updated = (qname, period, line)
                idx = next((i for i, entry in enumerate(target_list) if entry[0] == qname), None)
                if idx is None:
                    target_list.append(updated)
                else:
                    target_list[idx] = updated
            else:
                target_list.append((qname, period, line))
            label = "AutoSnapshot" if key == "autosnapshot" else raw_name
            self.state.supported_statements.append(f"L{line}: {label}({qname}, {period})")
            return None
        if key in {"save", "saveas", "saveovf", "saveovfas", "saveaschunk"}:
            qname = self._describe_quantity(args[0])
            fname = str(args[1]) if len(args) >= 2 and isinstance(args[1], str) else None
            self.state.one_shot_saves.append((qname, fname, line))
            self._snapshot_stage("save" if fname is None else "save_as", line, save_target=qname, save_filename=fname)
            return None
        if key in {"snapshot", "snapshotas"}:
            qname = self._describe_quantity(args[0])
            fname = str(args[1]) if len(args) >= 2 else None
            self.state.one_shot_snapshots.append((qname, fname, line))
            self.state.unsupported.append(
                UnsupportedItem(
                    line=line,
                    text=f"{raw_name}({qname})",
                    symbol=raw_name,
                    reason="one-shot image Snapshot() has no Fullmag equivalent (periodic study.snapshot requires every=)",
                    status="partial",
                )
            )
            return None
        if key == "chunk":
            return Mx3Chunking(safe_int(args[0]), safe_int(args[1]), safe_int(args[2]), safe_int(args[3]))

        # Custom fields / quantities / crops / tracking / unsupported extensions
        if key in {"const", "constvector", "customquantity", "add", "mul", "div", "dot", "cross", "madd", "mulmv", "shifted", "masked", "normalized", "runningaverage", "crop", "cropx", "cropy", "cropz", "croplayer", "cropregion"}:
            ncomp = 3 if key in {"constvector", "cross", "mulmv"} else (args[0].ncomp if args and isinstance(args[0], (SymbolicRuntimeValue, Mx3Slice)) else 1)
            return SymbolicRuntimeValue(f"{raw_name}(...)", ncomp, "", "custom_quantity", mesh_provider=self._current_mesh)
        if key in {"sum", "sumvector"}:
            return SymbolicRuntimeValue(f"{raw_name}(...)", 3 if key == "sumvector" else 1, "", "scalar_value")
        if key in {"fieldfromwirevectormask", "cpwvectormask", "cpwvectormaskgpu"}:
            self.state.unsupported.append(
                UnsupportedItem(
                    line=line,
                    text=f"{raw_name}(...)",
                    symbol=raw_name,
                    reason="analytic wire/CPW mask builder requires explicit MaskAntenna or VectorMask",
                    status="partial",
                )
            )
            return Mx3Slice(3, self.state.grid_size or (1, 1, 1), is_mask=True)
        if key == "ext_geomedge":
            axis = str(args[0]) if args else "+x"
            self.state.unsupported.append(
                UnsupportedItem(
                    line=line,
                    text=f"ext_GeomEdge({axis!r})",
                    symbol="ext_GeomEdge",
                    reason="ext_GeomEdge topological surface extraction is not available in Fullmag",
                    status="unsupported",
                )
            )
            return Mx3Shape("ExtGeomEdge", args=(axis,))
        if key == "exit":
            self.state.unsupported.append(
                UnsupportedItem(
                    line=line,
                    text="Exit()",
                    symbol="Exit",
                    reason="early Exit() recorded",
                    status="partial",
                )
            )
            return None
        if key == "runshell":
            self.state.unsupported.append(
                UnsupportedItem(
                    line=line,
                    text="RunShell(...)",
                    symbol="RunShell",
                    reason="host shell execution (RunShell) is never executed by the importer",
                    status="unsupported",
                )
            )
            return None

        reason_overrides = {
            "addfieldterm": "custom PDE field term AddFieldTerm(...) has no Fullmag StudyBuilder equivalent",
            "addedensterm": "custom energy density term AddEdensTerm(...) has no Fullmag StudyBuilder equivalent",
            "ext_makegrains": "2D Voronoi grain tessellation ext_makegrains(...) is not available in Fullmag",
            "ext_make3dgrains": "3D Voronoi grain tessellation ext_make3dgrains(...) is not available in Fullmag",
            "ext_grainboundaries": "Voronoi grain boundary reassignment ext_grainboundaries(...) is not available in Fullmag",
            "shift": "moving-window Shift(...) is not supported in Fullmag",
            "ext_centerwall": "moving-window ext_centerWall(...) is not supported in Fullmag",
            "ext_centerwallinlayer": "moving-window ext_centerWallInLayer(...) is not supported in Fullmag",
            "ext_centerwallinregion": "moving-window ext_centerWallInRegion(...) is not supported in Fullmag",
            "ext_centerbubble": "moving-window ext_centerBubble(...) is not supported in Fullmag",
            "ext_rmsurfacecharge": "surface-charge compensation ext_rmSurfaceCharge(...) is not supported in Fullmag",
            "feedbackloop": "real-time FeedbackLoop(...) is not supported in Fullmag",
            "ffttrack": "online NUDFT FftTrack(...) is not supported in Fullmag (use post-processing)",
        }
        self.state.unsupported.append(
            UnsupportedItem(
                line=line,
                text=f"{raw_name}(...)",
                symbol=raw_name,
                reason=reason_overrides.get(
                    key,
                    f"MuMax3 function '{raw_name}' has no automatic Fullmag DSL mapping",
                ),
                status="unsupported",
            )
        )
        return None

    def _describe_quantity(self, val: Any) -> str:
        if isinstance(val, SymbolicRuntimeValue):
            return val.name
        return str(val)

    def _eval_method_call(self, expr: MethodCallExpr, *, deferred: bool) -> Any:
        mkey = expr.method.lower()

        # Check deferred-argument methods BEFORE evaluating receiver/args eagerly
        if isinstance(expr.receiver, Ident):
            rkey = expr.receiver.name.lower()
            if mkey == "setregion" and rkey in _DEFERRED_CAPABLE_LVALUES:
                self._record_symbol(expr.receiver.name, expr.line, f"{expr.receiver.name}.SetRegion(...)")
                rid = safe_int(self.eval_expr(expr.args[0], deferred=False))
                val = self.eval_deferred_and_fix(expr.args[1])
                reg = self.state.regions.get(rid)
                if reg is None:
                    reg = RegionDef(rid, Mx3Shape("Universe"), expr.line, has_geometry=(rid == 0))
                    self.state.regions[rid] = reg
                reg.params[rkey] = val
                self.state.supported_statements.append(f"L{expr.line}: {expr.receiver.name}.SetRegion({rid}, ...)")
                return None

            if mkey == "add" and rkey in (_VECTOR_EXCITATIONS | _SCALAR_EXCITATIONS):
                self._record_symbol(expr.receiver.name, expr.line, f"{expr.receiver.name}.Add(...)")
                mask = self.eval_expr(expr.args[0], deferred=False)
                if isinstance(mask, Mx3Slice):
                    mask = mask.HostCopy()
                # IMPORTANT: .Add does NOT call Fix() in MuMax3!
                mult = self.eval_expr(expr.args[1], deferred=True)
                term = FieldAddTerm(target=rkey, mask=mask, multiplier=mult, line=expr.line)
                if rkey == "b_ext":
                    self.state.b_ext_extra_terms.append(term)
                    self.state.supported_statements.append(f"L{expr.line}: {expr.receiver.name}.Add(...)")
                else:
                    self.state.scalar_excitation_extra_terms.setdefault(rkey, []).append(term)
                    self.state.unsupported.append(
                        UnsupportedItem(
                            line=expr.line,
                            text=f"{expr.receiver.name}.Add(...)",
                            symbol=f"{expr.receiver.name}.Add",
                            reason=f"{expr.receiver.name}.Add(...) masked/time-dependent excitation is not supported in Fullmag",
                            status="unsupported",
                        )
                    )
                    if rkey == "j":
                        self.state.blockers.append(
                            f"{expr.receiver.name}.Add(...) masked/time-dependent current excitation is not supported in Fullmag"
                        )
                return None

        receiver = self.eval_expr(expr.receiver, deferred=deferred)
        args = [self.eval_expr(a, deferred=False) for a in expr.args]

        if isinstance(receiver, SymbolicRuntimeValue) and receiver.kind == "magnetization":
            if mkey == "set" and len(args) == 1:
                self.state.m_explicit = True
                self.state.m_initial = args[0]
                self.state.m_dirty_since_stage = True
                self.state.m_evolved = not (isinstance(args[0], Mx3Config) and args[0].kind == "Uniform" and not args[0].overlays)
                self.state.supported_statements.append(f"L{expr.line}: m.Set(...)")
                return None
            if mkey == "loadfile" and len(args) == 1:
                fname = str(args[0])
                asset_path, asset_err, is_sec = resolve_contained_asset_path(self.state.source_path, fname)
                if is_sec or (self.state.source_path is not None and asset_path is None):
                    reason = asset_err or f"magnetization asset {fname!r} could not be resolved safely"
                    self.state.unsupported.append(
                        UnsupportedItem(
                            line=expr.line,
                            text=f"m.LoadFile({fname!r})",
                            symbol="m.LoadFile",
                            reason=reason,
                            status="unsupported",
                        )
                    )
                    self.state.blockers.append(reason)
                    return None
                stored_path = asset_path.as_posix() if asset_path is not None else fname
                if self.state.source_path is None:
                    self.state.unsupported.append(
                        UnsupportedItem(
                            line=expr.line,
                            text=f"m.LoadFile({fname!r})",
                            symbol="m.LoadFile",
                            reason=asset_err or "relative magnetization asset could not be verified without source_path",
                            status="partial",
                        )
                    )
                self.state.m_explicit = True
                self.state.m_initial = ("loadfile", stored_path)
                self.state.m_dirty_since_stage = True
                self.state.m_evolved = True
                self.state.supported_statements.append(f"L{expr.line}: m.LoadFile({fname!r})")
                return None
            if self._has_solver_stage and mkey in {"setregion", "setinshape"}:
                # The region and shape collections describe the initial state only.
                symbol = "m.SetRegion" if mkey == "setregion" else "m.SetInShape"
                self.state.unsupported.append(
                    UnsupportedItem(
                        expr.line, f"{symbol}(...)", symbol,
                        "partial magnetization resets between solver stages are not supported",
                        "unsupported",
                    )
                )
                self.state.m_evolved = True
                return None
            if mkey == "setregion" and len(args) == 2:
                rid = safe_int(args[0])
                reg = self.state.regions.get(rid)
                if reg is None:
                    reg = RegionDef(rid, Mx3Shape("Universe"), expr.line, has_geometry=(rid == 0))
                    self.state.regions[rid] = reg
                reg.texture = args[1]
                self.state.m_evolved = True
                self.state.supported_statements.append(f"L{expr.line}: m.SetRegion({rid}, ...)")
                return None
            if mkey == "setinshape" and len(args) == 2:
                shape, cfg = args[0], args[1]
                if isinstance(shape, Mx3Shape) and isinstance(cfg, Mx3Config):
                    self.state.m_in_shape_ops.append((shape, cfg, expr.line))
                self.state.m_evolved = True
                self.state.supported_statements.append(f"L{expr.line}: m.SetInShape(...)")
                return None
            if mkey == "setarray" and len(args) == 1:
                self.state.m_explicit = True
                self.state.m_initial = ("set_array", args[0])
                self.state.m_evolved = True
                self.state.unsupported.append(
                    UnsupportedItem(
                        line=expr.line,
                        text="m.SetArray(...)",
                        symbol="m.SetArray",
                        reason="in-memory DataSlice m.SetArray requires external OVF/NPY asset for Fullmag SampledMagnetization",
                        status="partial",
                    )
                )
                return None
            if mkey == "setcell":
                self.state.m_set_cell_count += 1
                self.state.m_evolved = True
                if self.state.m_set_cell_count == 1:
                    self.state.unsupported.append(
                        UnsupportedItem(
                            line=expr.line,
                            text="m.SetCell(...)",
                            symbol="m.SetCell",
                            reason="per-cell m.SetCell initialization has no direct Fullmag DSL preset",
                            status="partial",
                        )
                    )
                return None

        if isinstance(receiver, SymbolicRuntimeValue) and receiver.kind == "regions":
            if mkey == "loadfile" and args:
                fname = str(args[0])
                self.state.unsupported.append(
                    UnsupportedItem(
                        line=expr.line,
                        text=f"regions.LoadFile({fname!r})",
                        symbol="regions.LoadFile",
                        reason="raster OVF region map loading is not supported by Fullmag CSG ObjectRegion",
                        status="unsupported",
                    )
                )
                return None
            if mkey == "setcell" and len(args) >= 4:
                self.state.unsupported.append(
                    UnsupportedItem(
                        line=expr.line,
                        text="regions.SetCell(...)",
                        symbol="regions.SetCell",
                        reason="per-cell regions.SetCell has no Fullmag ObjectRegion equivalent",
                        status="unsupported",
                    )
                )
                return None

        if isinstance(receiver, SymbolicRuntimeValue) and receiver.name in _DEFERRED_CAPABLE_LVALUES:
            if mkey == "set" and len(args) == 1:
                self._assign_engine_lvalue(receiver.name, receiver.name, args[0], expr.line)
                return None
            if mkey == "getregion" and len(args) == 1:
                rid = safe_int(args[0])
                reg = self.state.regions.get(rid)
                if reg and receiver.name in reg.params:
                    return self._eval_quantity_val(reg.params[receiver.name])
                return self._eval_quantity_val(self.state.globals_map.get(receiver.name, 0.0))
            if mkey == "removeextraterms":
                if receiver.name == "b_ext":
                    self.state.b_ext_extra_terms.clear()
                else:
                    self.state.scalar_excitation_extra_terms.pop(receiver.name, None)
                return None

        method_fn = self._find_ci_method(receiver, mkey)
        if method_fn is not None:
            return method_fn(*args)

        raise Mx3InterpretError(
            f"Unknown method '.{expr.method}' on {type(receiver).__name__}",
            line=expr.line,
        )

    @classmethod
    def _find_ci_method(cls, obj: Any, mkey: str) -> Callable[..., Any] | None:
        obj_type = type(obj)
        cmap = cls._CI_METHOD_CACHE.get(obj_type)
        if cmap is None:
            cmap = {}
            for attr in dir(obj_type):
                if attr.startswith("_"):
                    continue
                if callable(getattr(obj_type, attr, None)):
                    cmap[attr.lower()] = attr
            cls._CI_METHOD_CACHE[obj_type] = cmap
        attr_name = cmap.get(mkey)
        if attr_name is not None:
            candidate = getattr(obj, attr_name, None)
            if callable(candidate):
                return candidate
        for attr in dir(obj):
            if attr.startswith("_"):
                continue
            if attr.lower() == mkey:
                candidate = getattr(obj, attr)
                if callable(candidate):
                    return candidate
        return None
