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

_SUPERSCRIPTS = str.maketrans("-0123456789", "⁻⁰¹²³⁴⁵⁶⁷⁸⁹")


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


def _format_cpu_limit_label(fullmag: dict[str, Any]) -> str:
    cpu_lim = fullmag.get("cpu_container_limit")
    if isinstance(cpu_lim, dict):
        if cpu_lim.get("label"):
            return str(cpu_lim["label"])
        vcpu = cpu_lim.get("vcpu_quota")
        ft = cpu_lim.get("fullmag_cpu_threads") or fullmag.get("cpu_threads")
        ot = cpu_lim.get("omp_num_threads") or fullmag.get("omp_num_threads")
        parts = []
        if vcpu is not None:
            parts.append(f"NanoCpus={vcpu:g}")
        if ot or ft:
            parts.append(f"OMP={ot or '?'}/FULLMAG_CPU_THREADS={ft or '?'}")
        if parts:
            return " ".join(parts)
    ft = fullmag.get("cpu_threads")
    ot = fullmag.get("omp_num_threads")
    if ft or ot:
        return f"OMP_NUM_THREADS={ot or '?'}, FULLMAG_CPU_THREADS={ft or '?'}"
    return "unrecorded CPU limit"


def _fmt_sci_unicode(val: float, digits: int = 1) -> str:
    if val == 0.0:
        return "0"
    exp = int(math.floor(math.log10(abs(val))))
    mant = val / (10.0 ** exp)
    if round(mant, digits) >= 10.0:
        mant /= 10.0
        exp += 1
    return f"{mant:.{digits}f}×10{str(exp).translate(_SUPERSCRIPTS)}"


def _fmt_signed(val: float, fmt: str = ".3f") -> str:
    formatted = format(abs(val), fmt)
    return f"−{formatted}" if val < 0 else formatted


def _fmt_rel_pct(val: float, fmt: str = "+.2f") -> str:
    s = format(val, fmt) + "%"
    return s.replace("-", "−")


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
                if "telemetry" in r and r["telemetry"].get("peak_vram_bytes"):
                    note_parts.append(f"vram={r['telemetry']['peak_vram_bytes'] / (1024**2):.1f}MiB")
                elif "peak_vram_bytes" in r and r["peak_vram_bytes"]:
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
                "demag_solver": r.get("demag_backend") or r.get("demag_kernel_kind") or demag_default,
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

    parity_data = fullmag["parity_128nm"]

    fm_aligned_series: dict[str, list[dict[str, float]]] = {}
    fm_at_mx_times: dict[str, tuple[list[int], dict[str, list[float]]]] = {}
    for k, entry in parity_data.items():
        rows = entry["aligned_rows"]
        fm_aligned_series[k] = rows
        xs = [r["time"] for r in rows]
        valid_indices = [
            idx for idx, mx_r in enumerate(mx_rows) if xs[0] - 5e-15 <= mx_r["t"] <= xs[-1] + 5e-15
        ]
        eval_t = [min(max(mx_rows[idx]["t"], xs[0]), xs[-1]) for idx in valid_indices]
        fm_at_mx_times[k] = (
            valid_indices,
            {
                "mx": natural_cubic_spline(xs, [r["mx"] for r in rows], eval_t),
                "my": natural_cubic_spline(xs, [r["my"] for r in rows], eval_t),
                "mz": natural_cubic_spline(xs, [r["mz"] for r in rows], eval_t),
            },
        )

    def max_vec_pair(a_rows: list[dict[str, float]], b_rows: list[dict[str, float]]) -> tuple[float, list[float]]:
        b_by_ps = {int(round(r["time"] * 1e12)): r for r in b_rows}
        vec = []
        for a in a_rows:
            b = b_by_ps.get(int(round(a["time"] * 1e12)))
            if b is None:
                continue
            vec.append(math.sqrt((a["mx"] - b["mx"]) ** 2 + (a["my"] - b["my"]) ** 2 + (a["mz"] - b["mz"]) ** 2))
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
        valid_indices, s_mx = fm_at_mx_times[key]
        dmx = [abs(s_mx["mx"][i] - mx_rows[mx_idx]["mx"]) for i, mx_idx in enumerate(valid_indices)]
        dmy = [abs(s_mx["my"][i] - mx_rows[mx_idx]["my"]) for i, mx_idx in enumerate(valid_indices)]
        dmz = [abs(s_mx["mz"][i] - mx_rows[mx_idx]["mz"]) for i, mx_idx in enumerate(valid_indices)]
        dvec_mx = [
            math.sqrt(
                (s_mx["mx"][i] - mx_rows[mx_idx]["mx"]) ** 2
                + (s_mx["my"][i] - mx_rows[mx_idx]["my"]) ** 2
                + (s_mx["mz"][i] - mx_rows[mx_idx]["mz"]) ** 2
            )
            for i, mx_idx in enumerate(valid_indices)
        ]
        max_vs_fdm_fp64, vec_vs_fdm_fp64 = max_vec_pair(entry["aligned_rows"], fdm_fp64_rows)
        max_vs_fem_fp64, vec_vs_fem_fp64 = max_vec_pair(entry["aligned_rows"], fem_fp64_rows)

        has_synth = any(bool(r.get("synthesized_t0")) for r in entry["aligned_rows"])
        t0_flag = bool(entry.get("t0_available", False)) and not has_synth
        if "t0_available" not in entry and entry["aligned_rows"]:
            first_row = entry["aligned_rows"][0]
            t0_flag = (abs(first_row["time"] - 0.0) <= 5e-15) and not bool(first_row.get("synthesized_t0"))

        initial_e_demag_aJ = None
        if t0_flag:
            if entry.get("initial_E_demag_J") is not None:
                initial_e_demag_aJ = float(entry["initial_E_demag_J"]) * 1e18
            elif entry["aligned_rows"]:
                initial_e_demag_aJ = float(entry["aligned_rows"][0]["E_demag"]) * 1e18

        fin = entry["final"]
        mx_fin = mx_rows[-1]
        e_tot_rel_pct = (fin["E_total"] - mx_fin["E_total"]) / mx_fin["E_total"] * 100.0
        parity_summary["solvers"][key] = {
            "label": solver_labels[key],
            "table_source": entry.get("table_source"),
            "t0_available": t0_flag,
            "earliest_measured_sample": entry.get("earliest_measured_sample"),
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
            "initial_E_demag_aJ": initial_e_demag_aJ,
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
        "schema": "fullmag.mumax3-benchmark-summary.v2",
        "hardware": {
            "gpu0": mumax["gpu"],
            "mumax3_version": mumax.get("mumax3_version") or mumax.get("version") or "MuMax3 3.10",
            "fullmag_commit": fullmag["commit"],
            "fullmag_profile": fullmag["cargo_profile"],
            "dt_bench_s": float(fullmag.get("dt_bench_s") or 3.4e-14),
            "cpu_container_limit": _format_cpu_limit_label(fullmag),
            "fdm_gpu_abi_provenance": fullmag.get("fdm_gpu_abi_provenance"),
            "provenance": fullmag.get("provenance"),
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


def _by_key(rows: list[dict[str, Any]], key: str) -> dict[Any, dict[str, Any]]:
    return {r[key]: r for r in rows if key in r and r.get("status", "ok") == "ok"}


def _short_failure_reason(reason: str) -> tuple[str, str]:
    if "cudaHostAlloc" in reason:
        idx = reason.find("cudaHostAlloc")
        tail = reason[idx:]
        paren = tail.find(")")
        target = tail[: paren + 1] if paren != -1 else "cudaHostAlloc(...)"
        return "cudaHostAlloc OOM", f"{target} failed"
    if "out of memory" in reason.lower():
        return "OOM", reason[:64]
    return "failed", reason[:64]


def build_scaling_annotations(summary: dict[str, Any]) -> dict[str, Any]:
    """Compute all dynamic text, labels, coordinates, and speedups for plot_scaling."""
    hw = summary.get("hardware", {})
    sc = summary.get("scaling", {})

    dt_s = float(hw.get("dt_bench_s") or 3.4e-14)
    dt_fs = dt_s * 1e15
    gpu0 = str(hw.get("gpu0") or "GPU 0")
    commit_short = str(hw.get("fullmag_commit") or "unknown")[:8]
    profile = str(hw.get("fullmag_profile") or "backend-dev")
    subtitle = (
        f"4 nm Permalloy film (Ms = 800 kA/m, Aex = 13 pJ/m, α = 0.01, Bext = 10 mT y, "
        f"fix_dt = {dt_fs:g} fs, Heun)  |  GPU 0: {gpu0}  |  Fullmag {commit_short} ({profile})"
    )

    mx_fix_ok = _by_key(sc.get("mumax3_fixdt_34fs", []), "n")
    mx_adp_ok = _by_key(sc.get("mumax3_adaptive", []), "n")
    fp32_ok = _by_key(sc.get("fdm_gpu_fp32", []), "n")
    fp64_ok = _by_key(sc.get("fdm_gpu_fp64", []), "n")
    cpu_ok = _by_key(sc.get("fdm_cpu_fp64", []), "n")
    fem_gpu_ok = _by_key(sc.get("fem_gpu_fp64", []), "l_nm")
    fem_cpu_ok = _by_key(sc.get("fem_cpu_fp64", []), "l_nm")

    cpu_limit_str = str(hw.get("cpu_container_limit") or "unrecorded CPU limit")
    fdm_cpu_threads = None
    for row in cpu_ok.values():
        fdm_cpu_threads = row.get("resolved_cpu_threads")
        if fdm_cpu_threads:
            break
    fdm_cpu_tag = f"{fdm_cpu_threads}T" if fdm_cpu_threads else cpu_limit_str
    fdm_cpu_label = f"Fullmag FDM CPU FP64 ({fdm_cpu_tag})"

    fem_gpu_demag = "FEM Poisson"
    for row in fem_gpu_ok.values():
        if row.get("demag_backend"):
            fem_gpu_demag = str(row["demag_backend"])
            break
    fem_gpu_label = f"Fullmag FEM GPU FP64 ({fem_gpu_demag})"

    fem_cpu_demag = "CG+AMG"
    fem_cpu_rhs = 3.0
    fem_cpu_threads = fdm_cpu_threads
    for row in fem_cpu_ok.values():
        if row.get("demag_backend"):
            fem_cpu_demag = str(row["demag_backend"])
        if row.get("evals_per_step") is not None:
            fem_cpu_rhs = float(row["evals_per_step"])
        prov_thr = (row.get("provenance") or {}).get("runtime_threading") or {}
        if prov_thr.get("omp_num_threads"):
            fem_cpu_threads = prov_thr["omp_num_threads"]
        break
    fem_cpu_thr_txt = f", {fem_cpu_threads}T" if fem_cpu_threads else ""
    fem_cpu_label = f"Fullmag FEM CPU FP64 ({fem_cpu_demag}{fem_cpu_thr_txt}, {fem_cpu_rhs:g} rhs/step)"

    failed_fdm = [
        r for r in (sc.get("fdm_gpu_fp32", []) + sc.get("fdm_gpu_fp64", [])) if r.get("status") == "failed"
    ]
    oom_info = None
    if failed_fdm:
        f_row = failed_fdm[0]
        n_f = int(f_row["n"])
        cells_f = int(f_row["n_cells"])
        short_tag, detail_line = _short_failure_reason(str(f_row.get("reason") or ""))
        mx_top = mx_fix_ok[n_f]["m_cells_evals_per_s"] if n_f in mx_fix_ok else None
        oom_info = {
            "n": n_f,
            "n_cells": cells_f,
            "legend_label": f"{n_f}² FDM GPU: {short_tag}",
            "callout_line1": f"FDM GPU {n_f}² ({cells_f / 1e6:.2f}M cells): {short_tag} limit",
            "callout_line2": detail_line,
            "panel_b_label": f"{n_f}² FDM GPU {short_tag}",
            "mx_top_tp": mx_top,
        }

    callouts: list[dict[str, Any]] = []
    if fp32_ok:
        p32 = max(fp32_ok.values(), key=lambda r: float(r["m_cells_evals_per_s"]))
        n32 = int(p32["n"])
        tp32 = float(p32["m_cells_evals_per_s"])
        sub_parts: list[str] = []
        if n32 in mx_fix_ok:
            mx_v = float(mx_fix_ok[n32]["m_cells_evals_per_s"])
            sub_parts.append(f"{(tp32 - mx_v) / mx_v * 100.0:+.1f}% vs MuMax3 fixdt ({mx_v:.1f} M)")
        if n32 in mx_adp_ok:
            ad_v = float(mx_adp_ok[n32]["m_cells_evals_per_s"])
            sub_parts.append(f"{(tp32 - ad_v) / ad_v * 100.0:+.1f}% vs bench.mx3")
        callouts.append({
            "x_dof": float(p32["n_cells"]),
            "y_tp": tp32,
            "tx_dof": max(1.0e4, float(p32["n_cells"]) * 0.105),
            "ty_tp": min(1700.0, max(tp32 * 2.0, 200.0)),
            "line1": f"Fullmag FDM GPU FP32 peak: {tp32:.1f} M ({n32}²)",
            "line2": " | ".join(sub_parts) if sub_parts else f"{p32['ms_per_step']:.3f} ms/step",
            "accent": "#0284C7",
        })

    if fp64_ok:
        p64 = max(fp64_ok.values(), key=lambda r: float(r["m_cells_evals_per_s"]))
        n64 = int(p64["n"])
        tp64 = float(p64["m_cells_evals_per_s"])
        shared_largest = [n for n in fp64_ok if n in fp32_ok and n in mx_fix_ok and n != n64]
        if shared_largest:
            nl = max(shared_largest)
            sub64 = (
                f"{nl}²: {fp64_ok[nl]['m_cells_evals_per_s']:.1f} M "
                f"(FP32 {fp32_ok[nl]['m_cells_evals_per_s']:.1f} M vs MuMax3 {mx_fix_ok[nl]['m_cells_evals_per_s']:.1f} M)"
            )
        else:
            sub64 = f"{p64['ms_per_step']:.3f} ms/step"
        callouts.append({
            "x_dof": float(p64["n_cells"]),
            "y_tp": tp64,
            "tx_dof": float(p64["n_cells"]) * 1.25,
            "ty_tp": max(0.3, tp64 * 0.24),
            "line1": f"FDM GPU FP64 peak: {tp64:.1f} M ({n64}²)",
            "line2": sub64,
            "accent": "#7C3AED",
        })

    if fem_gpu_ok:
        pfem = max(fem_gpu_ok.values(), key=lambda r: float(r["m_mag_nodes_evals_per_s"]))
        tpfem = float(pfem["m_mag_nodes_evals_per_s"])
        callouts.append({
            "x_dof": float(pfem["n_mag_nodes"]),
            "y_tp": tpfem,
            "tx_dof": float(pfem["n_mag_nodes"]) * 32.0,
            "ty_tp": max(0.25, tpfem * 0.35),
            "line1": f"FEM GPU FP64 ({fem_gpu_demag}): {tpfem:.2f} M mag-nodes·evals/s",
            "line2": f"L={pfem['l_nm']} nm: {pfem['n_mag_nodes']:,} mag nodes ({pfem['n_total_nodes']:,} total), {pfem['ms_per_step']:.2f} ms/step",
            "accent": "#059669",
        })

    bullets: list[str] = []
    shared_32_mx = sorted(n for n in fp32_ok if n in mx_fix_ok)
    if shared_32_mx:
        n_ref1 = int(max(fp32_ok.values(), key=lambda r: float(r["m_cells_evals_per_s"]))["n"])
        if n_ref1 not in shared_32_mx:
            n_ref1 = shared_32_mx[-1]
        sp1 = float(mx_fix_ok[n_ref1]["ms_per_step"]) / float(fp32_ok[n_ref1]["ms_per_step"])
        frag1 = f"{sp1:.2f}× ({n_ref1}²: {fp32_ok[n_ref1]['ms_per_step']:.2f} vs {mx_fix_ok[n_ref1]['ms_per_step']:.2f} ms)"
        other = 256 if 256 in shared_32_mx and 256 != n_ref1 else next((n for n in shared_32_mx if n != n_ref1), None)
        if other is not None:
            sp2 = float(mx_fix_ok[other]["ms_per_step"]) / float(fp32_ok[other]["ms_per_step"])
            frag1 += f", {sp2:.2f}× ({other}²)"
        bullets.append(f"• FDM GPU32 vs MuMax3: {frag1}")

    shared_32_64 = sorted(n for n in fp32_ok if n in fp64_ok)
    if shared_32_64:
        n_ref2 = int(max(fp32_ok.values(), key=lambda r: float(r["m_cells_evals_per_s"]))["n"])
        if n_ref2 not in shared_32_64:
            n_ref2 = shared_32_64[-1]
        sp32_64 = float(fp64_ok[n_ref2]["ms_per_step"]) / float(fp32_ok[n_ref2]["ms_per_step"])
        bullets.append(
            f"• FDM GPU32 vs FP64: {sp32_64:.2f}× at {n_ref2}² ({fp32_ok[n_ref2]['ms_per_step']:.2f} vs {fp64_ok[n_ref2]['ms_per_step']:.2f} ms/step)"
        )

    shared_64_cpu = sorted(n for n in fp64_ok if n in cpu_ok)
    if shared_64_cpu:
        nc = shared_64_cpu[-1]
        sp_gpu_cpu = float(cpu_ok[nc]["ms_per_step"]) / float(fp64_ok[nc]["ms_per_step"])
        bullets.append(
            f"• FDM GPU64 vs CPU64 ({fdm_cpu_tag}): {sp_gpu_cpu:.1f}× at {nc}² ({fp64_ok[nc]['ms_per_step']:.2f} vs {cpu_ok[nc]['ms_per_step']:.2f} ms/step)"
        )

    shared_fem = sorted(l for l in fem_gpu_ok if l in fem_cpu_ok)
    if shared_fem:
        fem_parts = [
            f"{float(fem_cpu_ok[l]['ms_per_step']) / float(fem_gpu_ok[l]['ms_per_step']):.1f}× ({l} nm)"
            for l in shared_fem[-2:]
        ]
        fem_thr_tag = f"{fem_cpu_threads}T" if fem_cpu_threads else "CPU"
        bullets.append(f"• FEM GPU ({fem_gpu_demag}) vs CPU ({fem_cpu_demag}, {fem_thr_tag}): {', '.join(fem_parts)}")

    cli_rows = [r for r in sc.get("fdm_gpu_fp32_cli_crosscheck", []) if r.get("wall_s") or r.get("cli_wall_s")]
    if cli_rows:
        cli_walls = [float(r.get("wall_s") or r.get("cli_wall_s")) for r in cli_rows]
        cli_ns = [int(r["n"]) for r in cli_rows]
        cli_note = f"; CLI fullmag-bin adds {min(cli_walls):.1f}–{max(cli_walls):.1f} s JSON/startup for n={min(cli_ns)}..{max(cli_ns)}"
    else:
        cli_note = "; CLI fullmag-bin runs separately add startup/JSON I/O overhead"

    abi_note = "in-process libfullmag_fdm.so (3-repeat median + cudaDeviceSynchronize"
    abi_prov = hw.get("fdm_gpu_abi_provenance")
    if isinstance(abi_prov, dict) and abi_prov.get("demag_kernel_kind"):
        abi_note += f", kernel={abi_prov['demag_kernel_kind']}"
    abi_note += f"{cli_note})"

    footer = (
        f"Notes: MuMax3 ran /usr/bin/mumax3 (single-pass 100 steps on {gpu0}). "
        f"Fullmag FDM GPU measured {abi_note}. "
        f"CPU lanes ran inside Docker headless container ({cpu_limit_str}). "
        f"FEM CPU {fem_cpu_demag} logs {fem_cpu_rhs:g} RHS/Poisson evals per Heun step vs 2 on GPU/FDM."
    )

    return {
        "subtitle": subtitle,
        "fdm_cpu_label": fdm_cpu_label,
        "fem_gpu_label": fem_gpu_label,
        "fem_cpu_label": fem_cpu_label,
        "oom_info": oom_info,
        "callouts": callouts,
        "speedup_bullets": bullets,
        "footer": footer,
    }


def build_parity_annotations(summary: dict[str, Any]) -> dict[str, Any]:
    """Compute all dynamic text, pills, energy notes, and shifted-time notes for plot_parity."""
    par = summary["parity_128nm"]
    mx_rows = par["mumax3"]["rows"]
    sols = par["solvers"]

    fem_gpu = sols["parity_fem_gpu_fp64"]
    fem_cpu = sols["parity_fem_cpu_fp64"]
    fdm_gpu32 = sols["parity_fdm_gpu_fp32"]
    fdm_gpu64 = sols["parity_fdm_gpu_fp64"]
    fdm_cpu64 = sols["parity_fdm_cpu_fp64"]

    fem_nodes = fem_gpu.get("fem_nodes") or {}
    if fem_nodes.get("n_mag_nodes") and fem_nodes.get("n_total_nodes"):
        fem_mesh_txt = f"h=4 nm swept_prism {fem_nodes['n_mag_nodes']:,} mag / {fem_nodes['n_total_nodes']:,} total nodes FEM"
    else:
        fem_mesh_txt = "h=4 nm swept_prism FEM"

    subtitle = (
        f"Benchmark film: 128 × 128 × 4 nm Permalloy (32×32×1 @ 4 nm FDM  |  {fem_mesh_txt}), "
        "fix_dt = 0.1 ps, Bext = (0, 10 mT, 0), γLL = 1.7595×10¹¹ rad/(s·T)"
    )

    m0 = mx_rows[0]
    fdm_fin = fdm_gpu64["final"]
    fem_fin = fem_gpu["final"]
    if abs(fdm_fin["my"] - fem_fin["my"]) >= 0.002:
        my_pill = f"⟨my⟩: {_fmt_signed(m0['my'])} → {_fmt_signed(fdm_fin['my'])} (FDM) / {_fmt_signed(fem_fin['my'])} (FEM)"
    else:
        my_pill = f"⟨my⟩: {_fmt_signed(m0['my'])} → {_fmt_signed(fdm_fin['my'])}"

    panel_a_pills = [
        f"⟨mx⟩: {_fmt_signed(m0['mx'])} → {_fmt_signed(fdm_fin['mx'])} (FDM) / {_fmt_signed(fem_fin['mx'])} (FEM)",
        my_pill,
        f"⟨mz⟩: {_fmt_signed(m0['mz'])} → {_fmt_signed(fdm_fin['mz'])} (FDM) / {_fmt_signed(fem_fin['mz'])} (FEM)",
    ]

    fem_vs_mx = float(fem_gpu["max_vec_dm_vs_mumax3"])
    fdm_vs_mx = float(fdm_gpu64["max_vec_dm_vs_mumax3"])
    fp32_vs_64 = float(fdm_gpu32["max_vec_dm_vs_fdm_gpu_fp64"])
    fem_cpu_vs_gpu = float(fem_cpu["max_vec_dm_vs_fem_gpu_fp64"])
    fdm_cpu_vs_gpu = float(fdm_cpu64["max_vec_dm_vs_fdm_gpu_fp64"])

    panel_b_pills = [
        f"FEM GPU/CPU vs MuMax3: max {fem_vs_mx:.2e} (1-layer P1, 3×3×1 airbox/Robin; unconverged)",
        f"FDM GPU/CPU vs MuMax3: max {fdm_vs_mx:.2e}",
        f"FDM GPU FP32 vs FP64: max {fp32_vs_64:.2e}",
        f"FEM CPU vs FEM GPU FP64: max {fem_cpu_vs_gpu:.2e}",
        f"FDM CPU vs GPU FP64: max {fdm_cpu_vs_gpu:.2e}",
    ]

    mx_fin = par["mumax3"]["final"]
    fem_ediff_rel = abs(fem_cpu["final"]["E_total_aJ"] - fem_fin["E_total_aJ"]) / max(abs(fem_fin["E_total_aJ"]), 1e-30)

    e0_fdm = fdm_gpu64.get("initial_E_demag_aJ")
    e0_fem = fem_gpu.get("initial_E_demag_aJ")
    e0_mx = par["mumax3"].get("initial_E_demag_aJ")
    if e0_fem is not None and e0_fdm is not None and e0_mx is not None:
        e0_clause = f"E_demag(0) = {e0_fem:.3f} aJ (FEM) vs {e0_fdm:.3f} aJ (FDM) / {e0_mx:.3f} aJ (MuMax3)"
    elif e0_fdm is not None and e0_mx is not None:
        e0_clause = f"FEM t=0 unavailable; FDM E_demag(0) = {e0_fdm:.3f} aJ vs {e0_mx:.3f} aJ (MuMax3)"
    else:
        e0_clause = "initial t=0 demag energy unrecorded"

    notes = [
        f"• Fullmag FDM consistency: FP32 vs FP64 ≤ {_fmt_sci_unicode(fp32_vs_64)}; CPU vs GPU FP64 ≤ {_fmt_sci_unicode(fdm_cpu_vs_gpu)}.",
        f"• Fullmag FDM vs MuMax3: ΔE_total = {_fmt_rel_pct(fdm_fin['E_total_rel_delta_vs_mumax3_pct'], '+.3f')} ({fdm_fin['E_total_aJ']:.3f} vs {mx_fin['E_total_aJ']:.3f} aJ), max ||Δm||₂ = {_fmt_sci_unicode(fdm_vs_mx)}.",
        f"• Fullmag FEM GPU (cuDSS) vs CPU (CG+AMG): ≤ {_fmt_sci_unicode(fem_cpu_vs_gpu)} in m and {_fmt_sci_unicode(fem_ediff_rel, 0)} rel. in energy.",
        f"• FEM {_fmt_rel_pct(fem_fin['E_total_rel_delta_vs_mumax3_pct'], '+.1f')} E_total at tested 1-layer P1, 3×3×1 airbox/Robin mesh (discretization/BC factors not separated): {e0_clause}.",
    ]

    shifted = [
        f"{r['t'] * 1e12:.1f}"
        for r in mx_rows
        if abs(r["t"] * 1e12 - round(r["t"] * 1e12)) > 0.01
    ]
    shift_txt = f" (e.g. {', '.join(shifted[:2])} ps)" if shifted else ""
    footer = (
        f"Alignment note: MuMax3 TableAutoSave(1 ps) emits occasional +0.1 ps step crossings{shift_txt}. "
        "Panel B interpolates Fullmag trajectories via natural cubic spline onto exact MuMax3 timestamps."
    )

    return {
        "subtitle": subtitle,
        "panel_a_pills": panel_a_pills,
        "panel_b_pills": panel_b_pills,
        "notes": notes,
        "footer": footer,
    }


def plot_scaling(summary: dict[str, Any], out_plot_dir: Path) -> None:
    _, Pango, PangoCairo, _ = _load_cairo_stack()
    W, H = 2400, 1140
    ann = build_scaling_annotations(summary)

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
            ann["subtitle"],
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
                "label": ann["fdm_cpu_label"],
                "color": "#D97706",
                "dash": [],
                "width": 2.9,
                "marker": "tri_up",
                "pts": [(r["n_cells"], r["m_cells_evals_per_s"], r["ms_per_step"]) for r in sc["fdm_cpu_fp64"] if r.get("status") == "ok"],
            },
            {
                "label": ann["fem_gpu_label"],
                "color": "#059669",
                "dash": [],
                "width": 3.0,
                "marker": "tri_down",
                "pts": [(r["n_mag_nodes"], r["m_mag_nodes_evals_per_s"], r["ms_per_step"]) for r in sc["fem_gpu_fp64"] if r.get("status") == "ok"],
            },
            {
                "label": ann["fem_cpu_label"],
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

        if ann["oom_info"] is not None:
            lx_oom = 1815
            ly_oom = leg_y + 66
            draw_marker(ctx, lx_oom + 14, ly_oom, "cross", "#E11D48", size=5.5)
            draw_text(
                ctx,
                Pango,
                PangoCairo,
                ann["oom_info"]["legend_label"],
                lx_oom + 32,
                ly_oom,
                font="DejaVu Sans 14.5",
                color="#9F1239",
                valign="center",
            )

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

        for co in ann["callouts"]:
            callout(
                map_xl(co["x_dof"]),
                map_yl(co["y_tp"]),
                map_xl(co["tx_dof"]),
                map_yl(co["ty_tp"]),
                co["line1"],
                co["line2"],
                co["accent"],
            )

        oom = ann["oom_info"]
        if oom is not None:
            x_oom = map_xl(oom["n_cells"])
            top_tp = float(oom["mx_top_tp"]) if oom.get("mx_top_tp") else 500.0
            ctx.save()
            set_color(ctx, "#E11D48", 0.65)
            ctx.set_line_width(1.5)
            ctx.set_dash([5, 4])
            ctx.move_to(x_oom, map_yl(top_tp))
            ctx.line_to(x_oom, map_yl(0.08))
            ctx.stroke()
            ctx.restore()
            draw_marker(ctx, x_oom, map_yl(0.08), "cross", "#E11D48", size=6.5)
            callout(
                x_oom,
                map_yl(0.08),
                map_xl(1550000),
                map_yl(0.11),
                oom["callout_line1"],
                oom["callout_line2"],
                "#E11D48",
            )

        card_title = "Observed Speedup Summary (fixed-dt Heun)"
        bullets = ann["speedup_bullets"]
        tw_title, _ = text_size(ctx, Pango, PangoCairo, card_title, "DejaVu Sans Bold 14.5")
        max_bw = max([tw_title] + [text_size(ctx, Pango, PangoCairo, b, "DejaVu Sans 12")[0] for b in bullets])
        card_w = max(540.0, max_bw + 32.0)
        card_x = 1310.0 + 980.0 - card_w - 16.0
        card_y = 258.0 + 16.0
        card_h = max(72.0, 44.0 + len(bullets) * 23.0 + 8.0)
        round_rect(ctx, card_x, card_y, card_w, card_h, 9)
        set_color(ctx, "#FFFFFF", 0.96)
        ctx.fill_preserve()
        set_color(ctx, "#CBD5E1")
        ctx.set_line_width(1.5)
        ctx.stroke()

        draw_text(ctx, Pango, PangoCairo, card_title, card_x + 16, card_y + 11, font="DejaVu Sans Bold 14.5", color="#0F172A")
        for bi, btxt in enumerate(bullets):
            draw_text(ctx, Pango, PangoCairo, btxt, card_x + 16, card_y + 39 + bi * 23, font="DejaVu Sans 12", color="#334155")

        if oom is not None:
            xr_oom = map_xr(oom["n_cells"])
            draw_marker(ctx, xr_oom, map_yr(0.16), "cross", "#E11D48", size=6.5)
            draw_text(
                ctx,
                Pango,
                PangoCairo,
                oom["panel_b_label"],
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
            ann["footer"],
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
    ann = build_parity_annotations(summary)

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
            ann["subtitle"],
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

        pill(mx_px(6), my_px(0.86), ann["panel_a_pills"][0], "#334155")
        pill(mx_px(48), my_px(0.16), ann["panel_a_pills"][1], "#334155")
        pill(mx_px(20), my_px(-0.17), ann["panel_a_pills"][2], "#334155")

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

        def _tail_1_100(series: list[float]) -> list[float]:
            return series[1:] if len(series) == len(mx_rows) else series

        dev_curves = [
            ("Fullmag FEM GPU/CPU vs MuMax3", "#059669", [], 3.0, _tail_1_100(sols["parity_fem_gpu_fp64"]["vec_dm_vs_mumax3_series"])),
            ("Fullmag FDM GPU/CPU vs MuMax3", "#0284C7", [], 3.0, _tail_1_100(sols["parity_fdm_gpu_fp64"]["vec_dm_vs_mumax3_series"])),
            ("Fullmag FDM GPU FP32 vs FDM GPU FP64", "#7C3AED", [8, 5], 2.7, _tail_1_100(sols["parity_fdm_gpu_fp32"]["vec_dm_vs_fdm_gpu_fp64_series"])),
            ("Fullmag FEM CPU (CG+AMG) vs FEM GPU (cuDSS)", "#DC2626", [5, 4], 2.7, [max(x, y_floor * 1.05) for x in _tail_1_100(sols["parity_fem_cpu_fp64"]["vec_dm_vs_fem_gpu_fp64_series"])]),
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

        pill(b_px(10), b_py(3.9e-2), ann["panel_b_pills"][0], "#059669")
        pill(b_px(38), b_py(2.4e-3), ann["panel_b_pills"][1], "#0284C7")
        pill(b_px(25), b_py(1.8e-7), ann["panel_b_pills"][2], "#7C3AED")
        pill(b_px(32), b_py(4.2e-10), ann["panel_b_pills"][3], "#DC2626")
        pill(b_px(38), b_py(3.0e-12), ann["panel_b_pills"][4], "#D97706")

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
        nh = 315
        round_rect(ctx, nx, ny, nw, nh, 9)
        set_color(ctx, "#FFFFFF", 0.97)
        ctx.fill_preserve()
        set_color(ctx, "#059669", 0.80)
        ctx.set_line_width(1.6)
        ctx.stroke()
        draw_text(ctx, Pango, PangoCairo, "Physics & Discretization Summary", nx + 14, ny + 12, font="DejaVu Sans Bold 15", color="#0F172A", max_width=nw - 28)
        cur_y = ny + 42
        for ntxt in ann["notes"]:
            _, nh_txt = draw_text(ctx, Pango, PangoCairo, ntxt, nx + 14, cur_y, font="DejaVu Sans 13", color="#334155", max_width=nw - 28)
            cur_y += nh_txt + 8

        draw_text(
            ctx,
            Pango,
            PangoCairo,
            ann["footer"],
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
