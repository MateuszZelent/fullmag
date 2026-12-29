"""Render an API texture result with the same OOXML writer as the modal exporter."""
from __future__ import annotations

import itertools
import math
import os
import tempfile
from dataclasses import asdict
from pathlib import Path
from typing import Any, Mapping

from fullmag.analysis import pptx_report as ppt

_SECTIONS = {
    "classification_table": "mode_table",
    "mode_deep_dive_cards": "deep_dive_cards",
    "nonlinear_lattice_waveguide": "nonlinear_dynamics",
    "validity_limitations_bibliography": "limitations_bibliography",
    "modes": "spectrum_multiplets",
    "tracks": "nonlinear_dynamics",
    "waveguide": "nonlinear_dynamics",
    "lattice": "nonlinear_dynamics",
}


def _number(value: Any, scale: float = 1.0) -> str:
    if value is None:
        return "—"
    result = float(value) * scale
    if not math.isfinite(result):
        raise ValueError("Non-finite measurement in report")
    return f"{result:.7g}"


def _plot(samples, modes, palette):
    figure, _ = ppt._require_matplotlib()
    fig = figure(figsize=(10.2, 4.4), constrained_layout=True)
    ax = fig.subplots()
    ppt._style_ax(ax, palette)
    if modes:
        ax.bar([str(m["mode_id"]) for m in modes],
               [float(m["frequency_hz"]) * 1e-9 for m in modes], color=palette.mpl_accent1)
        ax.set_ylabel("Frequency (GHz)")
        ax.tick_params(axis="x", labelrotation=25)
    else:
        def key(point):
            return point["track_id"], point.get("segment_id", "")
        for (track_id, segment), points in itertools.groupby(sorted(samples, key=key), key=key):
            rows = sorted(points, key=lambda p: p["source_time_s"])
            # Never join samples across an explicit gap or a segment boundary.
            for _, group in itertools.groupby(enumerate(rows), lambda pair: pair[1].get("sequence", pair[0]) - pair[0]):
                part = [s for _, s in group]
                ts = [s["source_time_s"] * 1e9 for s in part]
                for index, name in enumerate(("u", "v")):
                    ax.plot(ts, [s["unwrapped_m"][index] * 1e9 for s in part],
                            marker=".", linewidth=1.5, linestyle="--" if index else "-",
                            label=f"{track_id} {segment} · {name}")
        ax.set_xlabel("Time (ns)")
        ax.set_ylabel("Unwrapped position (nm)")
        if 0 < len(ax.lines) <= 8:
            ax.legend(fontsize=8, loc="best")
    return ppt._finalize_png(fig, palette, 160)


def _domain_plots(summary, palette):
    """Render only source measurements. Missing frequency bins break the line."""
    figure, _ = ppt._require_matplotlib()
    def axes():
        fig = figure(figsize=(10.2, 4.4), constrained_layout=True)
        ax = fig.subplots()
        ppt._style_ax(ax, palette)
        return fig, ax

    positions = summary.get("positions_m")
    if positions:
        coordination = summary.get("coordination_numbers")
        if coordination is None or len(coordination) != len(positions):
            raise ValueError("Site coordination must match the measured positions")
        fig, ax = axes()
        points = ax.scatter([p[0] * 1e9 for p in positions], [p[1] * 1e9 for p in positions],
                            c=coordination, cmap="viridis", s=32)
        fig.colorbar(points, ax=ax, label="Neighbours")
        ax.set_aspect("equal", adjustable="datalim")
        ax.set(xlabel="u (nm)", ylabel="v (nm)")
        yield "Lattice coordination", "lattice", ppt._finalize_png(fig, palette, 160)
    ts = summary.get("times_s")
    if ts:
        curves = []
        if summary.get("drift_m"):
            curves.extend((label, [row[i] for row in summary["drift_m"]])
                          for i, label in enumerate(("Drift u", "Drift v")))
        for key, label in (("s_m", "Along the guide"), ("u_m", "Across the guide")):
            if summary.get(key):
                curves.append((label, summary[key]))
        if curves:
            fig, ax = axes()
            for label, series in curves:
                ax.plot([t * 1e9 for t in ts], [v * 1e9 if v is not None else math.nan for v in series],
                        label=label, linewidth=1.5, marker=".")
            ax.set(xlabel="Time (ns)", ylabel="Position or displacement (nm)")
            ax.legend(loc="best")
            yield "Motion in local coordinates", "transport", ppt._finalize_png(fig, palette, 160)
    scattering = summary.get("scattering") or {}
    frequencies = scattering.get("frequencies_hz")
    if frequencies:
        for keys, label, slot in (
            (("transmission_power", "reflection_power"), "Calibrated power ratio", "power"),
            (("relative_phase_shift_rad",), "Relative phase (rad)", "phase"),
        ):
            series = [(k, scattering.get(k)) for k in keys]
            series = [(k, values) for k, values in series if values and any(v is not None for v in values)]
            if not series:
                continue
            fig, ax = axes()
            for k, values in series:
                ax.plot([f * 1e-9 for f in frequencies], [v if v is not None else math.nan for v in values],
                        label=k.replace("_", " "), marker=".")
            ax.set(xlabel="Frequency (GHz)", ylabel=label)
            ax.legend(loc="best")
            yield label, slot, ppt._finalize_png(fig, palette, 160)


def export_texture_report(spec: Mapping[str, Any]) -> dict[str, Any]:
    """Export a completed worker payload or materialized API result without guessing missing data."""
    manifest = spec.get("manifest") or {}
    identity = manifest.get("result_id") or spec.get("analysis_id") or manifest.get("analysis_id")
    samples = spec.get("samples") or []
    summary = manifest.get("summary") or spec.get("summary") or {}
    modal = manifest.get("mode_classification") or spec.get("mode_classification") or {}
    modes = modal.get("modes") or []
    completeness = manifest.get("completeness") or spec.get("completeness") or {}
    if not identity or not (samples or modes or summary or spec.get("detections")):
        raise ValueError("A measured texture result is required for PPTX export")
    if manifest.get("complete") is False or completeness.get("is_complete") is False:
        raise ValueError("An incomplete result cannot be exported as a completed measurement")
    selected = set(spec.get("selected_mode_ids") or ())
    if selected:
        modes = [m for m in modes if m["mode_id"] in selected]
        if {m["mode_id"] for m in modes} != selected:
            raise ValueError("Requested modes are absent from this result")
    comparisons = spec.get("comparison_results") or []
    comparands = []
    observed = {identity}
    for ref in comparisons:
        ref_id = ref.get("result_id")
        if not ref_id or ref_id in observed or ref.get("completeness", {}).get("is_complete") is not True:
            raise ValueError("Comparison requires distinct, completed result IDs")
        if ref.get("operation") != manifest.get("operation") or ref.get("algorithm_version") != manifest.get("algorithm_version"):
            raise ValueError("Comparison requires the same operation and algorithm")
        for key in ("plane", "normal", "u_axis", "v_axis", "periodic_axes", "method_id"):
            if (ref.get("support") or {}).get(key) != (manifest.get("support") or {}).get(key):
                raise ValueError(f"Incompatible measurement support for comparison: {key}")
        observed.add(ref_id)
        comparands.append(ref)
    sections = {_SECTIONS.get(s, s) for s in (spec.get("include_sections") or ppt.ALL_SECTIONS_ORDERED)}
    if not sections.issubset(ppt.ALL_SECTIONS_ORDERED):
        raise ValueError("Unknown report section")
    palette = ppt._THEMES[spec.get("theme") or "publication_light"]
    path = ppt._validate_safe_output_path(spec["output_path"], overwrite=bool(spec.get("overwrite")))
    title = str(spec.get("title") or "Magnetic Textures")
    source = manifest.get("source") or {}
    provenance = manifest.get("provenance") or {}
    warnings = list(manifest.get("warnings") or spec.get("warnings") or [])
    slides: list[ppt._SlideSpec] = []
    media: dict[str, bytes] = {}
    records: list[ppt.PlotProvenanceRecord] = []

    def slide(section, heading, lines=()):
        page = ppt._SlideSpec(section, heading, str(identity))
        if lines:
            page.text_boxes.append(ppt._SlideTextBox(
                650000, 1380000, 10850000, 4670000,
                [(str(line), 1500, False, palette.text_hex, False) for line in lines],
                fill_hex=palette.surface_hex))
        page.notes_commentary = heading
        page.notes_provenance = {
            "result_id": identity, "source": source, "operation": manifest.get("operation", summary.get("operation")),
            "cache_key": manifest.get("cache_key"), "algorithm_version": manifest.get("algorithm_version"),
            "provenance": provenance, "python_script": provenance.get("python_script"),
            "comparison_sources": [{"result_id": m["result_id"], "source": m["source"]} for m in comparands],
            "protocol": summary.get("protocol_provenance"),
            "selected_mode_ids": sorted(selected), "completeness": completeness, "plot_provenance": [],
        }
        slides.append(page)
        return page

    def image(page, data, kind, slot):
        raw, digest, width, height = data
        name = f"image{len(media) + 1}.png"
        media[name] = raw
        caption = ppt.CAPTION_DATA_RENDER if kind == "data_render" else ppt.CAPTION_UI_CAPTURE
        record = ppt.PlotProvenanceRecord(slot, name, kind, caption, digest, width, height)
        records.append(record)
        scale = min(11000000 / width, 4600000 / height)
        w, h = int(scale * width), int(scale * height)
        page.images.append(ppt._SlideImagePlacement(
            "rIdImg1", name, (ppt.SLIDE_WIDTH_EMU - w) // 2, 1150000 + (4600000 - h) // 2, w, h, record))
        page.notes_provenance["plot_provenance"].append(asdict(record))

    def tables(section, heading, headers, rows):
        for start in range(0, len(rows), ppt.MAX_MODE_ROWS_PER_SLIDE):
            items = [headers, *rows[start:start + ppt.MAX_MODE_ROWS_PER_SLIDE]]
            page = slide(section, heading)
            page.tables.append(ppt._SlideTablePlacement(
                530000, 1460000, 11130000, min(4400000, len(items) * 435000),
                [11130000 // len(headers)] * len(headers), items))

    if "title_provenance" in sections:
        lane = provenance.get("resolved_execution") or {}
        slide("title_provenance", title, [
            f"Source    {source.get('source_id') or identity}",
            f"Stage    {source.get('stage_id') or '—'}      Dataset    {source.get('dataset_id') or '—'}",
            f"Backend    {lane.get('backend', 'unknown')}      Device    {lane.get('device', 'unknown')}",
            f"Measurement    {summary.get('operation') or manifest.get('operation') or '—'}",
            f"Trajectory samples    {len(samples)}      Selected modes    {len(modes)}",
            f"SHA-256    {source.get('content_sha256') or '—'}",
        ])
    if "equilibrium_topology" in sections:
        inv = modal.get("texture_invariants") or {}
        if inv:
            slide("equilibrium_topology", "Equilibrium and topology",
                  [f"{k}    {v}" for k, v in inv.items() if v is not None][:12])
        elif samples:
            first = {}
            for point in samples:
                first.setdefault(point["track_id"], point)
            tables("equilibrium_topology", "First measurement per track",
                   ["Track", "Time (ns)", "Local Q", "Radius (nm)"],
                   [[str(tid), _number(s["source_time_s"], 1e9), _number(s.get("q_local")),
                     _number(s.get("radius_m"), 1e9)] for tid, s in first.items()])
    if "spectrum_multiplets" in sections:
        for i in range(0, len(modes), 14):
            image(slide("spectrum_multiplets", "Mode frequencies"),
                  _plot([], modes[i:i+14], palette), "data_render", "spectrum")
    if "mode_table" in sections:
        tables("mode_table", "Mode classification", ["Mode", "f (GHz)", "nᵣ", "m", "n_z", "Purity"],
               [[m["mode_id"], _number(m["frequency_hz"], 1e-9),
                 *[_number(m.get(k)) for k in ("n_r", "m", "n_z", "purity")]] for m in modes])
    if "deep_dive_cards" in sections:
        for m in modes:
            slide("deep_dive_cards", f"{m['mode_id']}   ·   {_number(m['frequency_hz'], 1e-9)} GHz",
                  [f"{k}    {v}" for k, v in m.items() if isinstance(v, (int, float, str))][:12])
    if "nonlinear_dynamics" in sections:
        if samples:
            image(slide("nonlinear_dynamics", "Motion in the measurement plane"),
                  _plot(samples, [], palette), "data_render", "trajectory")
        for heading, slot, graphic in _domain_plots(summary, palette):
            image(slide("nonlinear_dynamics", heading), graphic, "data_render", slot)
        if comparands:
            tables("nonlinear_dynamics", "Measurement coverage by result",
                   ["Result ID", "Frames", "Tracks", "Detections", "Events"],
                   [[str(m["result_id"]), _number(m["completeness"].get("recorded_sample_count")),
                     _number(m.get("track_count")), _number(m.get("detection_count")), _number(m.get("event_count"))]
                    for m in [manifest, *comparands]])
        metrics = []
        for domain in (summary, manifest.get("thiele_fit"), manifest.get("bicoherence_3ms")):
            for k, v in (domain or {}).items():
                if isinstance(v, (int, float, str)) and k not in ("operation", "schema_version"):
                    metrics.append([k, str(v)])
        tables("nonlinear_dynamics", "Analysis results", ["Observable (SI unless specified)", "Value"], metrics)
    elif comparands:
        raise ValueError("Include the dynamics section for comparisons")
    if "limitations_bibliography" in sections:
        slide("limitations_bibliography", "Measurement limits and references",
              [*warnings[:5], "Only quantities present in the selected result are included.",
               *ppt.PRIMARY_BIBLIOGRAPHY_1080[:2]])
    if not slides:
        raise ValueError("The requested sections contain no measured data")
    for item in spec.get("ui_captures") or ():
        shot = ppt.UiCaptureAttachment(
            slot_id=item["slot_id"], label=item["label"], sha256=item.get("sha256"),
            png_bytes=item.get("png_bytes"), png_base64=item.get("png_base64"))
        image(slide("deep_dive_cards", shot.label), shot.resolve_verified_bytes(), "ui_capture", shot.slot_id)

    with tempfile.TemporaryDirectory(dir=path.parent, prefix=".texture-report-") as directory:
        staging = Path(directory) / "report.pptx"
        ppt._write_ooxml_package(staging, slides, media, palette, title)
        audit = ppt.verify_pptx_integrity(staging, expected_slides=len(slides),
                                         expected_image_sha256={r.media_name: r.sha256 for r in records})
        if spec.get("overwrite"):
            os.replace(staging, path)
        else:
            os.link(staging, path)
    return {
        "ok": True, "op": "run_job", "operation": "export_pptx", "output_path": str(path),
        "sha256": audit.sha256, "slide_count": audit.slide_count, "notes_count": audit.notes_count,
        "embedded_image_count": audit.embedded_image_count,
        "data_render_count": sum(r.kind == "data_render" for r in records),
        "ui_capture_count": sum(r.kind == "ui_capture" for r in records), "warnings": warnings,
    }
