#!/usr/bin/env python3
"""Aggregate MuMax3 3.10 and Fullmag FDM/FEM benchmarks and render SVG/PNG plots."""

from __future__ import annotations

import argparse
import csv
import json
import math
from pathlib import Path
from typing import Any


REPO_ROOT = Path(__file__).resolve().parents[3]
DEFAULT_SUMMARY_DIR = REPO_ROOT / "benchmarks" / "mumax3-fdm-fem"
DEFAULT_SUMMARY = DEFAULT_SUMMARY_DIR / "benchmark_summary.json"
DEFAULT_PLOT_DIR = REPO_ROOT / "docs" / "performance" / "mumax3-fdm-fem-benchmark-2026-11-30"


def _load_cairo_stack() -> tuple[Any, Any, Any, Any]:
    import cairo
    import gi

    gi.require_version("Pango", "1.0")
    gi.require_version("PangoCairo", "1.0")
    gi.require_version("Rsvg", "2.0")
    from gi.repository import Pango, PangoCairo, Rsvg

    return cairo, Pango, PangoCairo, Rsvg


def hex_rgb(code: str, alpha: float = 1.0) -> tuple[float, float, float, float]:
    h = code.lstrip("#")
    return (
        int(h[0:2], 16) / 255.0,
        int(h[2:4], 16) / 255.0,
        int(h[4:6], 16) / 255.0,
        alpha,
    )


def set_color(ctx: Any, code: str, alpha: float = 1.0) -> None:
    r, g, b, a = hex_rgb(code, alpha)
    ctx.set_source_rgba(r, g, b, a)


def round_rect(ctx: Any, x: float, y: float, w: float, h: float, r: float) -> None:
    r = min(r, w / 2.0, h / 2.0)
    ctx.new_sub_path()
    ctx.arc(x + w - r, y + r, r, -math.pi / 2.0, 0.0)
    ctx.arc(x + w - r, y + h - r, r, 0.0, math.pi / 2.0)
    ctx.arc(x + r, y + h - r, r, math.pi / 2.0, math.pi)
    ctx.arc(x + r, y + r, r, math.pi, 3.0 * math.pi / 2.0)
    ctx.close_path()


def draw_text(
    ctx: Any,
    Pango: Any,
    PangoCairo: Any,
    text: str,
    x: float,
    y: float,
    *,
    font: str = "DejaVu Sans 15",
    color: str = "#111827",
    alpha: float = 1.0,
    align: str = "left",
    valign: str = "top",
    angle: float = 0.0,
    max_width: float | None = None,
    use_markup: bool = False,
) -> tuple[float, float]:
    layout = PangoCairo.create_layout(ctx)
    layout.set_font_description(Pango.FontDescription.from_string(font))
    if max_width is not None:
        layout.set_width(int(max_width * Pango.SCALE))
    if use_markup:
        layout.set_markup(text, -1)
    else:
        layout.set_text(text, -1)
    w, h = layout.get_pixel_size()

    dx = 0.0
    if align == "center":
        dx = -w / 2.0
    elif align == "right":
        dx = -w

    dy = 0.0
    if valign == "center":
        dy = -h / 2.0
    elif valign == "bottom":
        dy = -h

    ctx.save()
    set_color(ctx, color, alpha)
    ctx.translate(x, y)
    if angle != 0.0:
        ctx.rotate(angle)
    ctx.move_to(dx, dy)
    PangoCairo.show_layout(ctx, layout)
    ctx.restore()
    return float(w), float(h)


def text_size(ctx: Any, Pango: Any, PangoCairo: Any, text: str, font: str, use_markup: bool = False) -> tuple[float, float]:
    layout = PangoCairo.create_layout(ctx)
    layout.set_font_description(Pango.FontDescription.from_string(font))
    if use_markup:
        layout.set_markup(text, -1)
    else:
        layout.set_text(text, -1)
    w, h = layout.get_pixel_size()
    return float(w), float(h)


def draw_marker(ctx: Any, x: float, y: float, shape: str, color: str, size: float = 6.5) -> None:
    ctx.save()
    if shape == "circle":
        ctx.arc(x, y, size, 0, 2 * math.pi)
        set_color(ctx, color)
        ctx.fill_preserve()
        set_color(ctx, "#FFFFFF")
        ctx.set_line_width(1.6)
        ctx.stroke()
    elif shape == "hollow_circle":
        ctx.arc(x, y, size, 0, 2 * math.pi)
        set_color(ctx, "#FFFFFF")
        ctx.fill_preserve()
        set_color(ctx, color)
        ctx.set_line_width(2.4)
        ctx.stroke()
    elif shape == "square":
        s = size * 1.7
        ctx.rectangle(x - s / 2.0, y - s / 2.0, s, s)
        set_color(ctx, color)
        ctx.fill_preserve()
        set_color(ctx, "#FFFFFF")
        ctx.set_line_width(1.5)
        ctx.stroke()
    elif shape == "diamond":
        r = size * 1.25
        ctx.new_path()
        ctx.move_to(x, y - r)
        ctx.line_to(x + r, y)
        ctx.line_to(x, y + r)
        ctx.line_to(x - r, y)
        ctx.close_path()
        set_color(ctx, color)
        ctx.fill_preserve()
        set_color(ctx, "#FFFFFF")
        ctx.set_line_width(1.5)
        ctx.stroke()
    elif shape == "tri_up":
        r = size * 1.3
        ctx.move_to(x, y - r)
        ctx.line_to(x + r * 0.9, y + r * 0.72)
        ctx.line_to(x - r * 0.9, y + r * 0.72)
        ctx.close_path()
        set_color(ctx, color)
        ctx.fill_preserve()
        set_color(ctx, "#FFFFFF")
        ctx.set_line_width(1.5)
        ctx.stroke()
    elif shape == "tri_down":
        r = size * 1.3
        ctx.move_to(x, y + r)
        ctx.line_to(x + r * 0.9, y - r * 0.72)
        ctx.line_to(x - r * 0.9, y - r * 0.72)
        ctx.close_path()
        set_color(ctx, color)
        ctx.fill_preserve()
        set_color(ctx, "#FFFFFF")
        ctx.set_line_width(1.5)
        ctx.stroke()
    elif shape == "star":
        r_out = size * 1.35
        r_in = size * 0.58
        for idx in range(10):
            ang = -math.pi / 2.0 + idx * math.pi / 5.0
            rad = r_out if idx % 2 == 0 else r_in
            px = x + rad * math.cos(ang)
            py = y + rad * math.sin(ang)
            if idx == 0:
                ctx.move_to(px, py)
            else:
                ctx.line_to(px, py)
        ctx.close_path()
        set_color(ctx, color)
        ctx.fill_preserve()
        set_color(ctx, "#FFFFFF")
        ctx.set_line_width(1.3)
        ctx.stroke()
    elif shape == "cross":
        r = size * 1.25
        set_color(ctx, color)
        ctx.set_line_width(3.0)
        ctx.move_to(x - r, y - r)
        ctx.line_to(x + r, y + r)
        ctx.move_to(x - r, y + r)
        ctx.line_to(x + r, y - r)
        ctx.stroke()
    ctx.restore()


def natural_cubic_spline(xs: list[float], ys: list[float], x_eval: list[float]) -> list[float]:
    n = len(xs)
    if n < 2:
        return [ys[0] for _ in x_eval]
    h = [xs[i + 1] - xs[i] for i in range(n - 1)]
    alpha = [0.0] * n
    for i in range(1, n - 1):
        alpha[i] = (3.0 / h[i]) * (ys[i + 1] - ys[i]) - (3.0 / h[i - 1]) * (ys[i] - ys[i - 1])
    l = [1.0] * n
    mu = [0.0] * n
    z = [0.0] * n
    for i in range(1, n - 1):
        l[i] = 2.0 * (xs[i + 1] - xs[i - 1]) - h[i - 1] * mu[i - 1]
        mu[i] = h[i] / l[i]
        z[i] = (alpha[i] - h[i - 1] * z[i - 1]) / l[i]
    c = [0.0] * n
    b = [0.0] * (n - 1)
    d = [0.0] * (n - 1)
    for j in range(n - 2, -1, -1):
        c[j] = z[j] - mu[j] * c[j + 1]
        b[j] = (ys[j + 1] - ys[j]) / h[j] - h[j] * (c[j + 1] + 2.0 * c[j]) / 3.0
        d[j] = (c[j + 1] - c[j]) / (3.0 * h[j])
    out: list[float] = []
    idx = 0
    for xv in x_eval:
        while idx < n - 2 and xv > xs[idx + 1]:
            idx += 1
        dx = xv - xs[idx]
        out.append(ys[idx] + b[idx] * dx + c[idx] * dx * dx + d[idx] * dx ** 3)
    return out


def load_mumax_parity_table(path: Path) -> tuple[list[str], list[dict[str, float]]]:
    headers: list[str] = []
    rows: list[dict[str, float]] = []
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.startswith("#"):
            headers = [part.split(" (")[0].lstrip("# ").strip() for part in line.split("\t")]
            continue
        if line.strip():
            vals = [float(x) for x in line.split("\t")]
            rows.append(dict(zip(headers, vals)))
    return headers, rows


def build_summary(
    *,
    mumax_json: Path,
    mumax_table: Path,
    fullmag_json: Path,
    out_summary_dir: Path,
) -> dict[str, Any]:
    mumax = json.loads(mumax_json.read_text(encoding="utf-8"))
    fullmag = json.loads(fullmag_json.read_text(encoding="utf-8"))
    _, mx_rows = load_mumax_parity_table(mumax_table)

    scaling_rows: list[dict[str, Any]] = []

    for r in mumax["fixdt_34fs"]:
        n = int(r["n"])
        scaling_rows.append({
            "solver": "MuMax3 3.10 (fixed-dt 34 fs)",
            "backend": "fdm",
            "device": "gpu",
            "precision": "single",
            "timing_method": "in_process_cuda_sync_fixdt",
            "size_label": f"{n}x{n}x1 (4 nm)",
            "n_dof_mag": int(r["n_cells"]),
            "n_dof_total": int(r["n_cells"]),
            "ms_per_step": float(r["ms_per_step"]),
            "throughput_m_evals_per_s": float(r["m_cells_evals_per_s"]),
            "demag_solver": "Newell_FFT_FP32",
            "status": "ok",
            "notes": f"wall={r['wall_s']:.4f}s, steps={r['steps']}, nevl={r['rhs_evals']}",
        })

    for r in mumax["adaptive"]:
        n = int(r["n"])
        scaling_rows.append({
            "solver": "MuMax3 3.10 (bench.mx3 adaptive)",
            "backend": "fdm",
            "device": "gpu",
            "precision": "single",
            "timing_method": "in_process_cuda_sync_adaptive",
            "size_label": f"{n}x{n}x1 (4 nm)",
            "n_dof_mag": int(r["n_cells"]),
            "n_dof_total": int(r["n_cells"]),
            "ms_per_step": float(r["ms_per_step"]),
            "throughput_m_evals_per_s": float(r["m_cells_evals_per_s"]),
            "demag_solver": "Newell_FFT_FP32",
            "status": "ok",
            "notes": f"wall={r['wall_s']:.4f}s, steps={r['steps']}, nevl={r['rhs_evals']}",
        })

    for key, label, dev, prec, backend, demag_default in [
        ("fdm_gpu_fp32", "Fullmag FDM GPU FP32", "gpu", "single", "fdm", "Newell_FFT_FP32_FP64_red"),
        ("fdm_gpu_fp64", "Fullmag FDM GPU FP64", "gpu", "double", "fdm", "Newell_FFT_FP64"),
        ("fdm_cpu_fp64", "Fullmag FDM CPU FP64", "cpu", "double", "fdm", "Newell_FFT_FP64_CPU"),
        ("fem_gpu_fp64", "Fullmag FEM GPU FP64", "gpu", "double", "fem", "cuDSS_direct"),
        ("fem_cpu_fp64", "Fullmag FEM CPU FP64", "cpu", "double", "fem", "CG+AMG"),
    ]:
        for r in fullmag.get(key, []):
            status = r.get("status", "unknown")
            if backend == "fdm":
                n = int(r["n"])
                size_label = f"{n}x{n}x1 (4 nm)"
                n_mag = int(r["n_cells"])
                n_tot = n_mag
                tp = r.get("m_cells_evals_per_s")
            else:
                l_nm = int(r["l_nm"])
                size_label = f"{l_nm}x{l_nm}x4 nm (h=4 nm)"
                n_mag = r.get("n_mag_nodes")
                n_tot = r.get("n_total_nodes")
                tp = r.get("m_mag_nodes_evals_per_s")

            note_parts = []
            if status == "ok":
                if "spread_pct" in r:
                    note_parts.append(f"spread={r['spread_pct']:.2f}%")
                if "peak_vram_bytes" in r and r["peak_vram_bytes"]:
                    note_parts.append(f"vram={r['peak_vram_bytes'] / (1024**2):.1f}MiB")
                if r.get("evals_per_step") is not None:
                    note_parts.append(f"rhs_evals/step={r['evals_per_step']}")
                if r.get("demag_iterations_mean") is not None:
                    note_parts.append(f"demag_iters={r['demag_iterations_mean']:.1f}")
            else:
                note_parts.append(str(r.get("reason", "")))

            scaling_rows.append({
                "solver": label,
                "backend": backend,
                "device": dev,
                "precision": prec,
                "timing_method": r.get("method") or "none",
                "size_label": size_label,
                "n_dof_mag": n_mag if n_mag is not None else "",
                "n_dof_total": n_tot if n_tot is not None else "",
                "ms_per_step": float(r["ms_per_step"]) if r.get("ms_per_step") is not None else "",
                "throughput_m_evals_per_s": float(tp) if tp is not None else "",
                "demag_solver": r.get("demag_backend") or demag_default,
                "status": status,
                "notes": "; ".join(note_parts),
            })

    out_summary_dir.mkdir(parents=True, exist_ok=True)
    summary_csv = out_summary_dir / "benchmark_summary.csv"
    summary_json = out_summary_dir / "benchmark_summary.json"

    with summary_csv.open("w", newline="", encoding="utf-8") as handle:
        fields = [
            "solver",
            "backend",
            "device",
            "precision",
            "timing_method",
            "size_label",
            "n_dof_mag",
            "n_dof_total",
            "ms_per_step",
            "throughput_m_evals_per_s",
            "demag_solver",
            "status",
            "notes",
        ]
        writer = csv.DictWriter(handle, fieldnames=fields)
        writer.writeheader()
        writer.writerows(scaling_rows)

    mx_times = [r["t"] for r in mx_rows]
    parity_data = fullmag["parity_128nm"]

    fm_aligned_series: dict[str, list[dict[str, float]]] = {}
    fm_at_mx_times: dict[str, dict[str, list[float]]] = {}
    for k, entry in parity_data.items():
        rows = entry["aligned_rows"]
        fm_aligned_series[k] = rows
        xs = [r["time"] for r in rows]
        fm_at_mx_times[k] = {
            "mx": natural_cubic_spline(xs, [r["mx"] for r in rows], mx_times),
            "my": natural_cubic_spline(xs, [r["my"] for r in rows], mx_times),
            "mz": natural_cubic_spline(xs, [r["mz"] for r in rows], mx_times),
        }

    def max_vec_pair(a_rows: list[dict[str, float]], b_rows: list[dict[str, float]]) -> tuple[float, list[float]]:
        vec = [
            math.sqrt((a["mx"] - b["mx"]) ** 2 + (a["my"] - b["my"]) ** 2 + (a["mz"] - b["mz"]) ** 2)
            for a, b in zip(a_rows, b_rows)
        ]
        return max(vec), vec

    fdm_fp64_rows = fm_aligned_series["parity_fdm_gpu_fp64"]
    fem_fp64_rows = fm_aligned_series["parity_fem_gpu_fp64"]

    parity_summary: dict[str, Any] = {
        "mumax3": {
            "label": "MuMax3 3.10 GPU FP32",
            "final": {
                "t": mx_rows[-1]["t"],
                "mx": mx_rows[-1]["mx"],
                "my": mx_rows[-1]["my"],
                "mz": mx_rows[-1]["mz"],
                "E_ex_J": mx_rows[-1]["E_exch"],
                "E_demag_J": mx_rows[-1]["E_demag"],
                "E_Zeeman_J": mx_rows[-1]["E_Zeeman"],
                "E_total_J": mx_rows[-1]["E_total"],
                "E_ex_aJ": mx_rows[-1]["E_exch"] * 1e18,
                "E_demag_aJ": mx_rows[-1]["E_demag"] * 1e18,
                "E_Zeeman_aJ": mx_rows[-1]["E_Zeeman"] * 1e18,
                "E_total_aJ": mx_rows[-1]["E_total"] * 1e18,
            },
            "initial_E_demag_aJ": mx_rows[0]["E_demag"] * 1e18,
            "wall_s": float(mumax["parity_128nm"]["wall_s"]),
            "rows": mx_rows,
        },
        "solvers": {},
    }

    solver_labels = {
        "parity_fdm_gpu_fp32": "Fullmag FDM GPU FP32",
        "parity_fdm_gpu_fp64": "Fullmag FDM GPU FP64",
        "parity_fdm_cpu_fp64": "Fullmag FDM CPU FP64",
        "parity_fem_gpu_fp64": "Fullmag FEM GPU FP64 (cuDSS)",
        "parity_fem_cpu_fp64": "Fullmag FEM CPU FP64 (CG+AMG)",
    }

    for key, entry in parity_data.items():
        s_mx = fm_at_mx_times[key]
        dmx = [abs(s_mx["mx"][i] - mx_rows[i]["mx"]) for i in range(len(mx_rows))]
        dmy = [abs(s_mx["my"][i] - mx_rows[i]["my"]) for i in range(len(mx_rows))]
        dmz = [abs(s_mx["mz"][i] - mx_rows[i]["mz"]) for i in range(len(mx_rows))]
        dvec_mx = [
            math.sqrt(
                (s_mx["mx"][i] - mx_rows[i]["mx"]) ** 2
                + (s_mx["my"][i] - mx_rows[i]["my"]) ** 2
                + (s_mx["mz"][i] - mx_rows[i]["mz"]) ** 2
            )
            for i in range(len(mx_rows))
        ]
        max_vs_fdm_fp64, vec_vs_fdm_fp64 = max_vec_pair(entry["aligned_rows"], fdm_fp64_rows)
        max_vs_fem_fp64, vec_vs_fem_fp64 = max_vec_pair(entry["aligned_rows"], fem_fp64_rows)

        fin = entry["final"]
        mx_fin = mx_rows[-1]
        e_tot_rel_pct = (fin["E_total"] - mx_fin["E_total"]) / mx_fin["E_total"] * 100.0
        parity_summary["solvers"][key] = {
            "label": solver_labels[key],
            "fem_nodes": entry.get("fem_nodes"),
            "execution_engine": entry.get("execution_engine"),
            "precision": entry.get("precision"),
            "max_abs_dmx_vs_mumax3": max(dmx),
            "max_abs_dmy_vs_mumax3": max(dmy),
            "max_abs_dmz_vs_mumax3": max(dmz),
            "max_vec_dm_vs_mumax3": max(dvec_mx),
            "vec_dm_vs_mumax3_series": dvec_mx,
            "max_vec_dm_vs_fdm_gpu_fp64": max_vs_fdm_fp64,
            "vec_dm_vs_fdm_gpu_fp64_series": vec_vs_fdm_fp64,
            "max_vec_dm_vs_fem_gpu_fp64": max_vs_fem_fp64,
            "vec_dm_vs_fem_gpu_fp64_series": vec_vs_fem_fp64,
            "initial_E_demag_aJ": entry["aligned_rows"][0]["E_demag"] * 1e18,
            "final": {
                "t": fin["time"],
                "mx": fin["mx"],
                "my": fin["my"],
                "mz": fin["mz"],
                "E_ex_J": fin["E_ex"],
                "E_demag_J": fin["E_demag"],
                "E_Zeeman_J": fin["E_ext"],
                "E_total_J": fin["E_total"],
                "E_ex_aJ": fin["E_ex"] * 1e18,
                "E_demag_aJ": fin["E_demag"] * 1e18,
                "E_Zeeman_aJ": fin["E_ext"] * 1e18,
                "E_total_aJ": fin["E_total"] * 1e18,
                "E_total_rel_delta_vs_mumax3_pct": e_tot_rel_pct,
            },
            "aligned_rows": entry["aligned_rows"],
        }

    summary = {
        "schema": "fullmag.mumax3-benchmark-summary.v1",
        "hardware": {
            "gpu0": mumax["gpu"],
            "fullmag_commit": fullmag["commit"],
            "fullmag_profile": fullmag["cargo_profile"],
            "cpu_container_limit": "NanoCpus=3 (OMP/FULLMAG_CPU_THREADS=4)",
        },
        "scaling": {
            "mumax3_fixdt_34fs": mumax["fixdt_34fs"],
            "mumax3_adaptive": mumax["adaptive"],
            "fdm_gpu_fp32": fullmag["fdm_gpu_fp32"],
            "fdm_gpu_fp64": fullmag["fdm_gpu_fp64"],
            "fdm_gpu_fp32_cli_crosscheck": fullmag.get("fdm_gpu_fp32_cli_crosscheck", []),
            "fdm_cpu_fp64": fullmag["fdm_cpu_fp64"],
            "fem_gpu_fp64": fullmag["fem_gpu_fp64"],
            "fem_cpu_fp64": fullmag["fem_cpu_fp64"],
        },
        "parity_128nm": parity_summary,
    }
    summary_json.write_text(json.dumps(summary, indent=2), encoding="utf-8")
    return summary


def draw_log_panel(
    ctx: Any,
    Pango: Any,
    PangoCairo: Any,
    px: float,
    py: float,
    pw: float,
    ph: float,
    *,
    x_min: float,
    x_max: float,
    y_min: float,
    y_max: float,
    x_exp_min: int,
    x_exp_max: int,
    y_exp_min: int,
    y_exp_max: int,
    title: str,
    xlabel: str,
    ylabel: str,
    y_tick_fmt: str = "pow",
) -> tuple[Any, Any]:
    lx0, lx1 = math.log10(x_min), math.log10(x_max)
    ly0, ly1 = math.log10(y_min), math.log10(y_max)

    def map_x(v: float) -> float:
        return px + (math.log10(v) - lx0) / (lx1 - lx0) * pw

    def map_y(v: float) -> float:
        return py + ph - (math.log10(v) - ly0) / (ly1 - ly0) * ph

    ctx.save()
    ctx.rectangle(px, py, pw, ph)
    set_color(ctx, "#F9FAFB")
    ctx.fill()

    ctx.save()
    ctx.rectangle(px, py, pw, ph)
    ctx.clip()

    for exp in range(x_exp_min - 1, x_exp_max + 2):
        base = 10.0 ** exp
        for mult in (2, 3, 4, 5, 6, 7, 8, 9):
            xv = mult * base
            if x_min < xv < x_max:
                gx = map_x(xv)
                ctx.set_line_width(0.8)
                set_color(ctx, "#EEF2F7")
                ctx.move_to(gx, py)
                ctx.line_to(gx, py + ph)
                ctx.stroke()
        if x_min <= base <= x_max:
            gx = map_x(base)
            ctx.set_line_width(1.2)
            set_color(ctx, "#DDE3EC")
            ctx.move_to(gx, py)
            ctx.line_to(gx, py + ph)
            ctx.stroke()

    for exp in range(y_exp_min - 1, y_exp_max + 2):
        base = 10.0 ** exp
        for mult in (2, 3, 4, 5, 6, 7, 8, 9):
            yv = mult * base
            if y_min < yv < y_max:
                gy = map_y(yv)
                ctx.set_line_width(0.8)
                set_color(ctx, "#EEF2F7")
                ctx.move_to(px, gy)
                ctx.line_to(px + pw, gy)
                ctx.stroke()
        if y_min <= base <= y_max:
            gy = map_y(base)
            ctx.set_line_width(1.2)
            set_color(ctx, "#DDE3EC")
            ctx.move_to(px, gy)
            ctx.line_to(px + pw, gy)
            ctx.stroke()

    ctx.restore()

    ctx.rectangle(px, py, pw, ph)
    set_color(ctx, "#94A3B8")
    ctx.set_line_width(1.6)
    ctx.stroke()

    for exp in range(x_exp_min, x_exp_max + 1):
        xv = 10.0 ** exp
        if x_min <= xv <= x_max:
            gx = map_x(xv)
            set_color(ctx, "#64748B")
            ctx.set_line_width(1.4)
            ctx.move_to(gx, py + ph)
            ctx.line_to(gx, py + ph + 7)
            ctx.stroke()
            draw_text(
                ctx,
                Pango,
                PangoCairo,
                f"10<sup>{exp}</sup>",
                gx,
                py + ph + 11,
                font="DejaVu Sans 15",
                color="#334155",
                align="center",
                valign="top",
                use_markup=True,
            )

    for exp in range(y_exp_min, y_exp_max + 1):
        yv = 10.0 ** exp
        if y_min <= yv <= y_max:
            gy = map_y(yv)
            set_color(ctx, "#64748B")
            ctx.set_line_width(1.4)
            ctx.move_to(px - 7, gy)
            ctx.line_to(px, gy)
            ctx.stroke()
            if y_tick_fmt == "dec" and -1 <= exp <= 3:
                lbl = {-1: "0.1", 0: "1", 1: "10", 2: "100", 3: "1000"}[exp]
                draw_text(
                    ctx, Pango, PangoCairo, lbl, px - 12, gy, font="DejaVu Sans 15", color="#334155", align="right", valign="center"
                )
            else:
                draw_text(
                    ctx,
                    Pango,
                    PangoCairo,
                    f"10<sup>{exp}</sup>",
                    px - 12,
                    gy,
                    font="DejaVu Sans 15",
                    color="#334155",
                    align="right",
                    valign="center",
                    use_markup=True,
                )

    draw_text(
        ctx, Pango, PangoCairo, title, px + pw / 2.0, py - 14, font="DejaVu Sans Bold 20", color="#0F172A", align="center", valign="bottom"
    )
    draw_text(
        ctx, Pango, PangoCairo, xlabel, px + pw / 2.0, py + ph + 44, font="DejaVu Sans Bold 16", color="#1E293B", align="center", valign="top", use_markup=True
    )
    draw_text(
        ctx, Pango, PangoCairo, ylabel, px - 74, py + ph / 2.0, font="DejaVu Sans Bold 16", color="#1E293B", align="center", valign="center", angle=-math.pi / 2.0, use_markup=True
    )
    ctx.restore()
    return map_x, map_y


def _render_svg_and_png(draw_fn: Any, out_stem: Path, w: int, h: int) -> None:
    cairo, _, _, Rsvg = _load_cairo_stack()
    out_stem.parent.mkdir(parents=True, exist_ok=True)
    svg_path = out_stem.with_suffix(".svg")
    png_path = out_stem.with_suffix(".png")

    surf = cairo.SVGSurface(str(svg_path), w, h)
    if hasattr(surf, "set_document_unit"):
        surf.set_document_unit(cairo.SVGUnit.PX)
    ctx = cairo.Context(surf)
    draw_fn(ctx)
    surf.finish()

    img = cairo.ImageSurface(cairo.FORMAT_ARGB32, w, h)
    ictx = cairo.Context(img)
    set_color(ictx, "#FFFFFF")
    ictx.rectangle(0, 0, w, h)
    ictx.fill()
    handle = Rsvg.Handle.new_from_file(str(svg_path))
    vp = Rsvg.Rectangle()
    vp.x, vp.y, vp.width, vp.height = 0.0, 0.0, float(w), float(h)
    handle.render_document(ictx, vp)
    img.write_to_png(str(png_path))


def plot_scaling(summary: dict[str, Any], out_plot_dir: Path) -> None:
    _, Pango, PangoCairo, _ = _load_cairo_stack()
    W, H = 2400, 1140

    def draw(ctx: Any) -> None:
        set_color(ctx, "#FFFFFF")
        ctx.rectangle(0, 0, W, H)
        ctx.fill()

        draw_text(
            ctx,
            Pango,
            PangoCairo,
            "Throughput & Step Latency Scaling: MuMax3 3.10 vs Fullmag (FDM & FEM)",
            120,
            26,
            font="DejaVu Sans Bold 29",
            color="#0F172A",
        )
        draw_text(
            ctx,
            Pango,
            PangoCairo,
            "4 nm Permalloy film (Ms = 800 kA/m, Aex = 13 pJ/m, α = 0.01, Bext = 10 mT y, fix_dt = 34 fs, Heun)  |  GPU 0: NVIDIA GeForce RTX 3080 10 GiB (cc=8.6)  |  Fullmag 5395c612 (-O3)",
            120,
            68,
            font="DejaVu Sans 16",
            color="#475569",
        )

        leg_x, leg_y, leg_w, leg_h = 120, 108, 2170, 92
        round_rect(ctx, leg_x, leg_y, leg_w, leg_h, 10)
        set_color(ctx, "#F8FAFC")
        ctx.fill_preserve()
        set_color(ctx, "#CBD5E1")
        ctx.set_line_width(1.4)
        ctx.stroke()

        sc = summary["scaling"]
        curves = [
            {
                "label": "MuMax3 3.10 GPU FP32 (fixed-dt 34 fs)",
                "color": "#111827",
                "dash": [],
                "width": 3.4,
                "marker": "circle",
                "pts": [(r["n_cells"], r["m_cells_evals_per_s"], r["ms_per_step"]) for r in sc["mumax3_fixdt_34fs"]],
            },
            {
                "label": "MuMax3 3.10 GPU FP32 (bench.mx3 adaptive)",
                "color": "#64748B",
                "dash": [10, 6],
                "width": 2.5,
                "marker": "hollow_circle",
                "pts": [(r["n_cells"], r["m_cells_evals_per_s"], r["ms_per_step"]) for r in sc["mumax3_adaptive"]],
            },
            {
                "label": "Fullmag FDM GPU FP32 (libfullmag_fdm.so)",
                "color": "#0284C7",
                "dash": [],
                "width": 3.5,
                "marker": "square",
                "pts": [(r["n_cells"], r["m_cells_evals_per_s"], r["ms_per_step"]) for r in sc["fdm_gpu_fp32"] if r.get("status") == "ok"],
            },
            {
                "label": "Fullmag FDM GPU FP64 (libfullmag_fdm.so)",
                "color": "#7C3AED",
                "dash": [],
                "width": 3.0,
                "marker": "diamond",
                "pts": [(r["n_cells"], r["m_cells_evals_per_s"], r["ms_per_step"]) for r in sc["fdm_gpu_fp64"] if r.get("status") == "ok"],
            },
            {
                "label": "Fullmag FDM CPU FP64 (3 vCPU / 4T)",
                "color": "#D97706",
                "dash": [],
                "width": 2.9,
                "marker": "tri_up",
                "pts": [(r["n_cells"], r["m_cells_evals_per_s"], r["ms_per_step"]) for r in sc["fdm_cpu_fp64"] if r.get("status") == "ok"],
            },
            {
                "label": "Fullmag FEM GPU FP64 (cuDSS_direct)",
                "color": "#059669",
                "dash": [],
                "width": 3.0,
                "marker": "tri_down",
                "pts": [(r["n_mag_nodes"], r["m_mag_nodes_evals_per_s"], r["ms_per_step"]) for r in sc["fem_gpu_fp64"] if r.get("status") == "ok"],
            },
            {
                "label": "Fullmag FEM CPU FP64 (CG+AMG, 4T, 3 rhs/step)",
                "color": "#DC2626",
                "dash": [],
                "width": 2.9,
                "marker": "star",
                "pts": [(r["n_mag_nodes"], r["m_mag_nodes_evals_per_s"], r["ms_per_step"]) for r in sc["fem_cpu_fp64"] if r.get("status") == "ok"],
            },
        ]

        cols_row1 = curves[:4]
        cols_row2 = curves[4:]
        x_slots_1 = [148, 690, 1255, 1790]
        x_slots_2 = [148, 690, 1185]
        for idx, c in enumerate(cols_row1):
            lx = x_slots_1[idx]
            ly = leg_y + 27
            ctx.save()
            set_color(ctx, c["color"])
            ctx.set_line_width(c["width"])
            if c["dash"]:
                ctx.set_dash(c["dash"])
            ctx.move_to(lx, ly)
            ctx.line_to(lx + 40, ly)
            ctx.stroke()
            ctx.restore()
            draw_marker(ctx, lx + 20, ly, c["marker"], c["color"], size=6.0)
            draw_text(ctx, Pango, PangoCairo, c["label"], lx + 50, ly, font="DejaVu Sans 15", color="#1E293B", valign="center")

        for idx, c in enumerate(cols_row2):
            lx = x_slots_2[idx]
            ly = leg_y + 66
            ctx.save()
            set_color(ctx, c["color"])
            ctx.set_line_width(c["width"])
            ctx.move_to(lx, ly)
            ctx.line_to(lx + 40, ly)
            ctx.stroke()
            ctx.restore()
            draw_marker(ctx, lx + 20, ly, c["marker"], c["color"], size=6.0)
            draw_text(ctx, Pango, PangoCairo, c["label"], lx + 50, ly, font="DejaVu Sans 15", color="#1E293B", valign="center")

        lx_oom = 1815
        ly_oom = leg_y + 66
        draw_marker(ctx, lx_oom + 14, ly_oom, "cross", "#E11D48", size=5.5)
        draw_text(ctx, Pango, PangoCairo, "4096² FDM GPU: cudaHostAlloc OOM", lx_oom + 32, ly_oom, font="DejaVu Sans 14.5", color="#9F1239", valign="center")

        map_xl, map_yl = draw_log_panel(
            ctx,
            Pango,
            PangoCairo,
            135,
            258,
            980,
            735,
            x_min=400.0,
            x_max=2.8e7,
            y_min=0.04,
            y_max=2200.0,
            x_exp_min=3,
            x_exp_max=7,
            y_exp_min=-1,
            y_exp_max=3,
            title="A. Solver Throughput vs Problem Size",
            xlabel="Magnetic DOF N  (FDM cells  |  FEM magnetic nodes)",
            ylabel="Throughput  (M cells·evals/s  |  M nodes·evals/s)",
            y_tick_fmt="dec",
        )

        map_xr, map_yr = draw_log_panel(
            ctx,
            Pango,
            PangoCairo,
            1310,
            258,
            980,
            735,
            x_min=400.0,
            x_max=2.8e7,
            y_min=0.09,
            y_max=850.0,
            x_exp_min=3,
            x_exp_max=7,
            y_exp_min=-1,
            y_exp_max=2,
            title="B. Integration Step Latency vs Problem Size",
            xlabel="Magnetic DOF N  (FDM cells  |  FEM magnetic nodes)",
            ylabel="Wall Time per Step  (ms / step)",
            y_tick_fmt="dec",
        )

        for c in curves:
            pts = c["pts"]
            ctx.save()
            set_color(ctx, c["color"])
            ctx.set_line_width(c["width"])
            if c["dash"]:
                ctx.set_dash(c["dash"])
            for i, (xv, yv, _) in enumerate(pts):
                px_v, py_v = map_xl(xv), map_yl(yv)
                if i == 0:
                    ctx.move_to(px_v, py_v)
                else:
                    ctx.line_to(px_v, py_v)
            ctx.stroke()
            ctx.restore()
            for xv, yv, _ in pts:
                draw_marker(ctx, map_xl(xv), map_yl(yv), c["marker"], c["color"], size=6.2)

            ctx.save()
            set_color(ctx, c["color"])
            ctx.set_line_width(c["width"])
            if c["dash"]:
                ctx.set_dash(c["dash"])
            for i, (xv, _, lv) in enumerate(pts):
                px_v, py_v = map_xr(xv), map_yr(lv)
                if i == 0:
                    ctx.move_to(px_v, py_v)
                else:
                    ctx.line_to(px_v, py_v)
            ctx.stroke()
            ctx.restore()
            for xv, _, lv in pts:
                draw_marker(ctx, map_xr(xv), map_yr(lv), c["marker"], c["color"], size=6.2)

        def callout(
            cx: float,
            cy: float,
            tx: float,
            ty: float,
            line1: str,
            line2: str | None,
            accent: str,
            box_align: str = "center",
        ) -> None:
            w1, h1 = text_size(ctx, Pango, PangoCairo, line1, "DejaVu Sans Bold 14")
            w2, h2 = (text_size(ctx, Pango, PangoCairo, line2, "DejaVu Sans 13") if line2 else (0.0, 0.0))
            bw = max(w1, w2) + 20
            bh = h1 + (h2 + 4 if line2 else 0.0) + 14
            if box_align == "left":
                bx = tx
            elif box_align == "right":
                bx = tx - bw
            else:
                bx = tx - bw / 2.0
            by = ty - bh / 2.0

            ctx.save()
            set_color(ctx, accent, 0.85)
            ctx.set_line_width(1.6)
            anchor_x = max(bx, min(cx, bx + bw))
            anchor_y = max(by, min(cy, by + bh))
            ctx.move_to(cx, cy)
            ctx.line_to(anchor_x, anchor_y)
            ctx.stroke()
            ctx.arc(cx, cy, 3.5, 0, 2 * math.pi)
            ctx.fill()
            ctx.restore()

            round_rect(ctx, bx, by, bw, bh, 7)
            set_color(ctx, "#FFFFFF", 0.95)
            ctx.fill_preserve()
            set_color(ctx, accent, 0.85)
            ctx.set_line_width(1.4)
            ctx.stroke()
            draw_text(ctx, Pango, PangoCairo, line1, bx + 10, by + 7, font="DejaVu Sans Bold 14", color="#0F172A")
            if line2:
                draw_text(ctx, Pango, PangoCairo, line2, bx + 10, by + 7 + h1 + 3, font="DejaVu Sans 13", color="#334155")

        callout(
            map_xl(1048576),
            map_yl(667.906),
            map_xl(110000),
            map_yl(1350.0),
            "Fullmag FDM GPU FP32 peak: 667.9 M (1024²)",
            "+12.4% vs MuMax3 fixdt (594.0 M) | +14.6% vs bench.mx3",
            "#0284C7",
        )
        callout(
            map_xl(1048576),
            map_yl(115.371),
            map_xl(1350000),
            map_yl(28.0),
            "FDM GPU FP64 peak: 115.4 M (1024²)",
            "2048²: 112.4 M (FP32 615.6 M vs MuMax3 599.9 M)",
            "#7C3AED",
        )
        callout(
            map_xl(38490),
            map_yl(10.836),
            map_xl(1250000),
            map_yl(3.8),
            "FEM GPU FP64 (cuDSS): 10.84 M mag-nodes·evals/s",
            "L=512 nm: 38,490 mag nodes (48,496 total), 7.10 ms/step",
            "#059669",
        )

        x_oom = map_xl(16777216)
        ctx.save()
        set_color(ctx, "#E11D48", 0.65)
        ctx.set_line_width(1.5)
        ctx.set_dash([5, 4])
        ctx.move_to(x_oom, map_yl(544.69))
        ctx.line_to(x_oom, map_yl(0.08))
        ctx.stroke()
        ctx.restore()
        draw_marker(ctx, x_oom, map_yl(0.08), "cross", "#E11D48", size=6.5)
        callout(
            x_oom,
            map_yl(0.08),
            map_xl(1550000),
            map_yl(0.11),
            "FDM GPU 4096² (16.78M cells): OOM limit",
            "cudaHostAlloc(async_preview_pool.host_xyz) failed",
            "#E11D48",
        )

        card_title = "Observed Speedup Summary (fixed-dt Heun)"
        bullets = [
            "• FDM GPU32 vs MuMax3: 1.12× (1024²: 3.14 vs 3.53 ms), 2.03× (256²)",
            "• FDM GPU32 vs FP64: 5.79× at 1024² (3.14 vs 18.18 ms/step)",
            "• FDM GPU64 vs CPU64 (4T): 40.2× at 256² (1.37 vs 55.18 ms/step)",
            "• FEM GPU (cuDSS) vs CPU (CG+AMG, 4T): 31.2× (128 nm), 28.3× (256 nm)",
        ]
        tw_title, _ = text_size(ctx, Pango, PangoCairo, card_title, "DejaVu Sans Bold 14.5")
        max_bw = max([tw_title] + [text_size(ctx, Pango, PangoCairo, b, "DejaVu Sans 12")[0] for b in bullets])
        card_w = max(540.0, max_bw + 32.0)
        card_x = 1310.0 + 980.0 - card_w - 16.0
        card_y = 258.0 + 16.0
        card_h = 138.0
        round_rect(ctx, card_x, card_y, card_w, card_h, 9)
        set_color(ctx, "#FFFFFF", 0.96)
        ctx.fill_preserve()
        set_color(ctx, "#CBD5E1")
        ctx.set_line_width(1.5)
        ctx.stroke()

        draw_text(ctx, Pango, PangoCairo, card_title, card_x + 16, card_y + 11, font="DejaVu Sans Bold 14.5", color="#0F172A")
        for bi, btxt in enumerate(bullets):
            draw_text(ctx, Pango, PangoCairo, btxt, card_x + 16, card_y + 39 + bi * 23, font="DejaVu Sans 12", color="#334155")

        xr_oom = map_xr(16777216)
        draw_marker(ctx, xr_oom, map_yr(0.16), "cross", "#E11D48", size=6.5)
        draw_text(
            ctx,
            Pango,
            PangoCairo,
            "4096² FDM GPU OOM",
            xr_oom - 12,
            map_yr(0.16),
            font="DejaVu Sans Bold 13.5",
            color="#9F1239",
            align="right",
            valign="center",
        )

        draw_text(
            ctx,
            Pango,
            PangoCairo,
            "Notes: MuMax3 3.10 ran native /usr/bin/mumax3 (CUDA 11.5 cc=75 PTX on RTX 3080 cc=8.6). Fullmag FDM GPU measured in-process via libfullmag_fdm.so + cudaDeviceSynchronize() (matching bench.mx3; CLI fullmag-bin adds 8.8–16.4 s JSON I/O for n=32..256). CPU lanes ran inside Docker headless container (NanoCpus=3, OMP/CPU=4T). FEM CPU CG+AMG logs 3 RHS/Poisson solves per Heun step vs 2 on GPU/FDM.",
            120,
            1068,
            font="DejaVu Sans 13.5",
            color="#475569",
            max_width=2170,
        )

    _render_svg_and_png(draw, out_plot_dir / "benchmark_throughput_scaling", W, H)


def plot_parity(summary: dict[str, Any], out_plot_dir: Path) -> None:
    _, Pango, PangoCairo, _ = _load_cairo_stack()
    W, H = 2400, 1440
    par = summary["parity_128nm"]
    mx_rows = par["mumax3"]["rows"]
    sols = par["solvers"]

    def draw(ctx: Any) -> None:
        set_color(ctx, "#FFFFFF")
        ctx.rectangle(0, 0, W, H)
        ctx.fill()

        draw_text(
            ctx,
            Pango,
            PangoCairo,
            "100 ps Precession Physics & Energy Parity: MuMax3 3.10 vs Fullmag FDM & FEM",
            120,
            26,
            font="DejaVu Sans Bold 29",
            color="#0F172A",
        )
        draw_text(
            ctx,
            Pango,
            PangoCairo,
            "Benchmark film: 128 × 128 × 4 nm Permalloy (32×32×1 @ 4 nm FDM  |  h=4 nm swept_prism 2,530 mag / 4,687 total nodes FEM), fix_dt = 0.1 ps, Bext = (0, 10 mT, 0), γLL = 1.7595×10¹¹ rad/(s·T)",
            120,
            68,
            font="DejaVu Sans 16",
            color="#475569",
        )

        round_rect(ctx, 120, 108, 2170, 56, 10)
        set_color(ctx, "#F8FAFC")
        ctx.fill_preserve()
        set_color(ctx, "#CBD5E1")
        ctx.set_line_width(1.4)
        ctx.stroke()

        solver_specs = [
            ("mumax3", "MuMax3 3.10 GPU FP32", "#111827", [], 3.4),
            ("parity_fdm_gpu_fp32", "Fullmag FDM GPU FP32", "#0284C7", [], 2.8),
            ("parity_fdm_gpu_fp64", "Fullmag FDM GPU FP64", "#7C3AED", [7, 4], 2.6),
            ("parity_fdm_cpu_fp64", "Fullmag FDM CPU FP64", "#D97706", [3, 4], 2.4),
            ("parity_fem_gpu_fp64", "Fullmag FEM GPU FP64 (cuDSS)", "#059669", [], 2.8),
            ("parity_fem_cpu_fp64", "Fullmag FEM CPU FP64 (CG+AMG)", "#DC2626", [8, 4], 2.5),
        ]
        lx_slots = [148, 455, 785, 1115, 1445, 1845]
        for idx, (_, lbl, col, dash, lw) in enumerate(solver_specs):
            lx = lx_slots[idx]
            ly = 136
            ctx.save()
            set_color(ctx, col)
            ctx.set_line_width(lw)
            if dash:
                ctx.set_dash(dash)
            ctx.move_to(lx, ly)
            ctx.line_to(lx + 34, ly)
            ctx.stroke()
            ctx.restore()
            draw_text(ctx, Pango, PangoCairo, lbl, lx + 42, ly, font="DejaVu Sans 15", color="#1E293B", valign="center")

        ax, ay, aw, ah = 135, 224, 980, 480
        ctx.rectangle(ax, ay, aw, ah)
        set_color(ctx, "#F9FAFB")
        ctx.fill()

        def mx_px(t_ps: float) -> float:
            return ax + (t_ps / 100.0) * aw

        def my_px(val: float) -> float:
            return ay + ah - ((val - (-0.25)) / (1.15 - (-0.25))) * ah

        for t_tick in range(0, 101, 20):
            gx = mx_px(t_tick)
            ctx.set_line_width(1.1)
            set_color(ctx, "#DDE3EC")
            ctx.move_to(gx, ay)
            ctx.line_to(gx, ay + ah)
            ctx.stroke()
            draw_text(ctx, Pango, PangoCairo, f"{t_tick}", gx, ay + ah + 10, font="DejaVu Sans 15", color="#334155", align="center")

        for m_tick in (-0.2, 0.0, 0.2, 0.4, 0.6, 0.8, 1.0):
            gy = my_px(m_tick)
            ctx.set_line_width(1.6 if abs(m_tick) < 1e-9 else 1.1)
            set_color(ctx, "#94A3B8" if abs(m_tick) < 1e-9 else "#DDE3EC")
            ctx.move_to(ax, gy)
            ctx.line_to(ax + aw, gy)
            ctx.stroke()
            draw_text(ctx, Pango, PangoCairo, f"{m_tick:.1f}", ax - 10, gy, font="DejaVu Sans 15", color="#334155", align="right", valign="center")

        ctx.rectangle(ax, ay, aw, ah)
        set_color(ctx, "#94A3B8")
        ctx.set_line_width(1.6)
        ctx.stroke()

        draw_text(ctx, Pango, PangoCairo, "A. Spatially Averaged Magnetization ⟨m(t)⟩ (0–100 ps)", ax + aw / 2.0, ay - 14, font="DejaVu Sans Bold 20", color="#0F172A", align="center", valign="bottom")
        draw_text(ctx, Pango, PangoCairo, "Time t  (ps)", ax + aw / 2.0, ay + ah + 40, font="DejaVu Sans Bold 16", color="#1E293B", align="center")
        draw_text(ctx, Pango, PangoCairo, "⟨mx⟩, ⟨my⟩, ⟨mz⟩", ax - 70, ay + ah / 2.0, font="DejaVu Sans Bold 16", color="#1E293B", align="center", valign="center", angle=-math.pi / 2.0)

        for skey, _, col, dash, lw in solver_specs:
            if skey == "mumax3":
                pts = [(r["t"] * 1e12, r["mx"], r["my"], r["mz"]) for r in mx_rows]
            else:
                pts = [(r["time"] * 1e12, r["mx"], r["my"], r["mz"]) for r in sols[skey]["aligned_rows"]]
            for comp_idx in (1, 2, 3):
                ctx.save()
                set_color(ctx, col)
                ctx.set_line_width(lw)
                if dash:
                    ctx.set_dash(dash)
                for pi, p in enumerate(pts):
                    px_v, py_v = mx_px(p[0]), my_px(p[comp_idx])
                    if pi == 0:
                        ctx.move_to(px_v, py_v)
                    else:
                        ctx.line_to(px_v, py_v)
                ctx.stroke()
                ctx.restore()

        def pill(cx: float, cy: float, text: str, col: str) -> None:
            tw, th = text_size(ctx, Pango, PangoCairo, text, "DejaVu Sans Bold 14")
            round_rect(ctx, cx - 8, cy - th / 2.0 - 4, tw + 16, th + 8, 6)
            set_color(ctx, "#FFFFFF", 0.92)
            ctx.fill_preserve()
            set_color(ctx, col, 0.7)
            ctx.set_line_width(1.2)
            ctx.stroke()
            draw_text(ctx, Pango, PangoCairo, text, cx, cy, font="DejaVu Sans Bold 14", color="#0F172A", valign="center")

        pill(mx_px(6), my_px(0.86), "⟨mx⟩: 1.000 → 0.397 (FDM) / 0.414 (FEM)", "#334155")
        pill(mx_px(48), my_px(0.16), "⟨my⟩: 0.000 → 0.864", "#334155")
        pill(mx_px(20), my_px(-0.17), "⟨mz⟩: 0.000 → −0.099 (FDM) / −0.111 (FEM)", "#334155")

        bx, by, bw, bh = 1310, 224, 980, 480
        y_floor = 1e-12
        y_ceil = 0.1
        ly0, ly1 = math.log10(y_floor), math.log10(y_ceil)

        def b_px(t_ps: float) -> float:
            return bx + (t_ps / 100.0) * bw

        def b_py(val: float) -> float:
            clipped = max(y_floor, min(y_ceil, val))
            return by + bh - (math.log10(clipped) - ly0) / (ly1 - ly0) * bh

        ctx.rectangle(bx, by, bw, bh)
        set_color(ctx, "#F9FAFB")
        ctx.fill()

        for t_tick in range(0, 101, 20):
            gx = b_px(t_tick)
            ctx.set_line_width(1.1)
            set_color(ctx, "#DDE3EC")
            ctx.move_to(gx, by)
            ctx.line_to(gx, by + bh)
            ctx.stroke()
            draw_text(ctx, Pango, PangoCairo, f"{t_tick}", gx, by + bh + 10, font="DejaVu Sans 15", color="#334155", align="center")

        for exp in (-12, -10, -8, -6, -4, -2, -1):
            yv = 10.0 ** exp
            gy = b_py(yv)
            ctx.set_line_width(1.1)
            set_color(ctx, "#DDE3EC")
            ctx.move_to(bx, gy)
            ctx.line_to(bx + bw, gy)
            ctx.stroke()
            draw_text(
                ctx,
                Pango,
                PangoCairo,
                f"10<sup>{exp}</sup>",
                bx - 10,
                gy,
                font="DejaVu Sans 14.5",
                color="#334155",
                align="right",
                valign="center",
                use_markup=True,
            )

        ctx.rectangle(bx, by, bw, bh)
        set_color(ctx, "#94A3B8")
        ctx.set_line_width(1.6)
        ctx.stroke()

        draw_text(ctx, Pango, PangoCairo, "B. Vector Trajectory Deviation ||Δm(t)||₂ (1–100 ps)", bx + bw / 2.0, by - 14, font="DejaVu Sans Bold 20", color="#0F172A", align="center", valign="bottom")
        draw_text(ctx, Pango, PangoCairo, "Time t  (ps)", bx + bw / 2.0, by + bh + 40, font="DejaVu Sans Bold 16", color="#1E293B", align="center")
        draw_text(ctx, Pango, PangoCairo, "||Δm(t)||₂", bx - 72, by + bh / 2.0, font="DejaVu Sans Bold 16", color="#1E293B", align="center", valign="center", angle=-math.pi / 2.0)

        t_vals = [r["t"] * 1e12 for r in mx_rows[1:]]
        dev_curves = [
            ("Fullmag FEM GPU/CPU vs MuMax3", "#059669", [], 3.0, sols["parity_fem_gpu_fp64"]["vec_dm_vs_mumax3_series"][1:]),
            ("Fullmag FDM GPU/CPU vs MuMax3", "#0284C7", [], 3.0, sols["parity_fdm_gpu_fp64"]["vec_dm_vs_mumax3_series"][1:]),
            ("Fullmag FDM GPU FP32 vs FDM GPU FP64", "#7C3AED", [8, 5], 2.7, sols["parity_fdm_gpu_fp32"]["vec_dm_vs_fdm_gpu_fp64_series"][1:]),
            ("Fullmag FEM CPU (CG+AMG) vs FEM GPU (cuDSS)", "#DC2626", [5, 4], 2.7, [max(x, y_floor * 1.05) for x in sols["parity_fem_cpu_fp64"]["vec_dm_vs_fem_gpu_fp64_series"][1:]]),
        ]
        for _, col, dash, lw, ys in dev_curves:
            ctx.save()
            set_color(ctx, col)
            ctx.set_line_width(lw)
            if dash:
                ctx.set_dash(dash)
            for idx, (tv, yv) in enumerate(zip(t_vals, ys)):
                px_v, py_v = b_px(tv), b_py(yv)
                if idx == 0:
                    ctx.move_to(px_v, py_v)
                else:
                    ctx.line_to(px_v, py_v)
            ctx.stroke()
            ctx.restore()

        pill(b_px(16), b_py(3.9e-2), f"FEM GPU/CPU vs MuMax3: max {sols['parity_fem_gpu_fp64']['max_vec_dm_vs_mumax3']:.2e} (1-layer P1 edge)", "#059669")
        pill(b_px(38), b_py(2.4e-3), f"FDM GPU/CPU vs MuMax3: max {sols['parity_fdm_gpu_fp64']['max_vec_dm_vs_mumax3']:.2e}", "#0284C7")
        pill(b_px(25), b_py(1.8e-7), f"FDM GPU FP32 vs FP64: max {sols['parity_fdm_gpu_fp32']['max_vec_dm_vs_fdm_gpu_fp64']:.2e}", "#7C3AED")
        pill(b_px(32), b_py(4.2e-10), f"FEM CPU vs FEM GPU FP64: max {sols['parity_fem_cpu_fp64']['max_vec_dm_vs_fem_gpu_fp64']:.2e}", "#DC2626")
        pill(b_px(38), b_py(3.0e-12), f"FDM CPU vs GPU FP64: max {sols['parity_fdm_cpu_fp64']['max_vec_dm_vs_fdm_gpu_fp64']:.2e} (<10⁻¹² floor)", "#D97706")

        cx, cy, cw, ch = 135, 815, 2155, 495
        emin, emax = -0.68, 1.55

        def ey_px(val: float) -> float:
            return cy + ch - ((val - emin) / (emax - emin)) * ch

        ctx.rectangle(cx, cy, cw, ch)
        set_color(ctx, "#F9FAFB")
        ctx.fill()

        for etick in (-0.5, 0.0, 0.5, 1.0, 1.5):
            gy = ey_px(etick)
            ctx.set_line_width(1.7 if abs(etick) < 1e-9 else 1.1)
            set_color(ctx, "#64748B" if abs(etick) < 1e-9 else "#DDE3EC")
            ctx.move_to(cx, gy)
            ctx.line_to(cx + cw, gy)
            ctx.stroke()
            draw_text(ctx, Pango, PangoCairo, f"{etick:.1f}", cx - 12, gy, font="DejaVu Sans 15", color="#334155", align="right", valign="center")

        ctx.rectangle(cx, cy, cw, ch)
        set_color(ctx, "#94A3B8")
        ctx.set_line_width(1.6)
        ctx.stroke()

        draw_text(ctx, Pango, PangoCairo, "C. Final Energy Breakdown at t = 100 ps (128 × 128 × 4 nm)", cx + cw / 2.0, cy - 14, font="DejaVu Sans Bold 20", color="#0F172A", align="center", valign="bottom")
        draw_text(ctx, Pango, PangoCairo, "Energy  (aJ = 10⁻¹⁸ J)", cx - 70, cy + ch / 2.0, font="DejaVu Sans Bold 16", color="#1E293B", align="center", valign="center", angle=-math.pi / 2.0)

        energy_keys = [
            ("E_ex_aJ", "E_ex (Exchange)"),
            ("E_demag_aJ", "E_demag (Demag)"),
            ("E_Zeeman_aJ", "E_Zeeman (External)"),
            ("E_total_aJ", "E_total (Total)"),
        ]
        bar_solvers = [
            ("mumax3", "MuMax3", "#111827"),
            ("parity_fdm_gpu_fp32", "FDM GPU32", "#0284C7"),
            ("parity_fdm_gpu_fp64", "FDM GPU64", "#7C3AED"),
            ("parity_fdm_cpu_fp64", "FDM CPU64", "#D97706"),
            ("parity_fem_gpu_fp64", "FEM GPU64", "#059669"),
            ("parity_fem_cpu_fp64", "FEM CPU64", "#DC2626"),
        ]

        group_w = cw / len(energy_keys)
        bar_w = 52.0
        bar_gap = 12.0
        total_bars_w = len(bar_solvers) * bar_w + (len(bar_solvers) - 1) * bar_gap
        y_zero = ey_px(0.0)

        for gi, (ekey, elabel) in enumerate(energy_keys):
            gx_center = cx + (gi + 0.5) * group_w
            start_x = gx_center - total_bars_w / 2.0
            if gi > 0:
                sep_x = cx + gi * group_w
                ctx.save()
                set_color(ctx, "#CBD5E1")
                ctx.set_line_width(1.2)
                ctx.set_dash([6, 5])
                ctx.move_to(sep_x, cy + 10)
                ctx.line_to(sep_x, cy + ch - 10)
                ctx.stroke()
                ctx.restore()

            for bi, (skey, _, bcol) in enumerate(bar_solvers):
                bx_v = start_x + bi * (bar_w + bar_gap)
                if skey == "mumax3":
                    eval_aJ = par["mumax3"]["final"][ekey]
                else:
                    eval_aJ = sols[skey]["final"][ekey]
                by_v = ey_px(eval_aJ)
                rect_y = min(y_zero, by_v)
                rect_h = abs(by_v - y_zero)

                ctx.rectangle(bx_v, rect_y, bar_w, rect_h)
                set_color(ctx, bcol, 0.88)
                ctx.fill_preserve()
                set_color(ctx, bcol, 1.0)
                ctx.set_line_width(1.5)
                ctx.stroke()

                val_txt = f"{eval_aJ:.3f}"
                if eval_aJ >= 0:
                    draw_text(ctx, Pango, PangoCairo, val_txt, bx_v + bar_w / 2.0, by_v - 6, font="DejaVu Sans Bold 12.5", color="#0F172A", align="center", valign="bottom")
                else:
                    draw_text(ctx, Pango, PangoCairo, val_txt, bx_v + bar_w / 2.0, by_v + 6, font="DejaVu Sans Bold 12.5", color="#0F172A", align="center", valign="top")

            draw_text(ctx, Pango, PangoCairo, elabel, gx_center, cy + ch + 14, font="DejaVu Sans Bold 16", color="#1E293B", align="center", valign="top")

        nx = cx + 2.03 * group_w
        ny = cy + 16
        nw = group_w * 0.94
        nh = 292
        round_rect(ctx, nx, ny, nw, nh, 9)
        set_color(ctx, "#FFFFFF", 0.97)
        ctx.fill_preserve()
        set_color(ctx, "#059669", 0.80)
        ctx.set_line_width(1.6)
        ctx.stroke()
        draw_text(ctx, Pango, PangoCairo, "Physics & Discretization Summary", nx + 14, ny + 12, font="DejaVu Sans Bold 15", color="#0F172A", max_width=nw - 28)
        notes = [
            "• Fullmag FDM consistency: FP32 vs FP64 ≤ 5.7×10⁻⁸; CPU vs GPU FP64 ≤ 5.8×10⁻¹⁶.",
            "• Fullmag FDM vs MuMax3: ΔE_total = +0.187% (1.035 vs 1.033 aJ), max ||Δm||₂ = 9.8×10⁻⁴.",
            "• Fullmag FEM GPU (cuDSS) vs CPU (CG+AMG): ≤ 3.6×10⁻¹¹ in m and 10⁻¹⁰ in energy.",
            "• FEM −21.8% E_total reflects 1-layer swept_prism P1 continuous-φ edge smoothing: E_demag(0) = 0.865 aJ (FEM) vs 1.102 aJ (FDM) / 1.099 aJ (MuMax3).",
        ]
        cur_y = ny + 42
        for ntxt in notes:
            _, nh_txt = draw_text(ctx, Pango, PangoCairo, ntxt, nx + 14, cur_y, font="DejaVu Sans 13", color="#334155", max_width=nw - 28)
            cur_y += nh_txt + 8

        draw_text(
            ctx,
            Pango,
            PangoCairo,
            "Alignment note: MuMax3 TableAutoSave(1 ps) emits occasional +0.1 ps step crossings (e.g. 3.1, 44.1 ps). Panel B interpolates Fullmag trajectories via natural cubic spline (verified <1.3×10⁻⁷ accuracy against FEM 0.1 ps data) onto exact MuMax3 timestamps.",
            120,
            1382,
            font="DejaVu Sans 13.5",
            color="#475569",
            max_width=2170,
        )

    _render_svg_and_png(draw, out_plot_dir / "benchmark_physics_parity", W, H)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--from-summary",
        type=Path,
        default=DEFAULT_SUMMARY,
        help="Render plots directly from an existing benchmark_summary.json.",
    )
    parser.add_argument(
        "--input-dir",
        type=Path,
        default=None,
        help="Aggregate mumax3_results.json, mumax3/parity_128nm.out/table.txt, and fullmag_results.json.",
    )
    parser.add_argument("--out-summary-dir", type=Path, default=DEFAULT_SUMMARY_DIR)
    parser.add_argument("--out-plot-dir", type=Path, default=DEFAULT_PLOT_DIR)
    parser.add_argument("--no-plots", action="store_true", help="Aggregate CSV/JSON without rendering plots.")
    args = parser.parse_args(argv)

    if args.input_dir is not None:
        in_dir = args.input_dir
        summary = build_summary(
            mumax_json=in_dir / "mumax3_results.json",
            mumax_table=in_dir / "mumax3" / "parity_128nm.out" / "table.txt",
            fullmag_json=in_dir / "fullmag_results.json",
            out_summary_dir=args.out_summary_dir,
        )
        print("Wrote:", args.out_summary_dir / "benchmark_summary.json", args.out_summary_dir / "benchmark_summary.csv")
    else:
        summary = json.loads(args.from_summary.read_text(encoding="utf-8"))

    if not args.no_plots:
        plot_scaling(summary, args.out_plot_dir)
        plot_parity(summary, args.out_plot_dir)
        for stem in ("benchmark_throughput_scaling", "benchmark_physics_parity"):
            for ext in (".svg", ".png"):
                p = args.out_plot_dir / f"{stem}{ext}"
                print(" ", p, p.stat().st_size, "bytes")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
