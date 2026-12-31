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
    if modes:
        ax = fig.subplots()
        ppt._style_ax(ax, palette)
        ax.bar([str(m["mode_id"]) for m in modes],
               [float(m["frequency_hz"]) * 1e-9 for m in modes], color=palette.mpl_accent1)
        ax.set_ylabel("Frequency (GHz)")
        ax.tick_params(axis="x", labelrotation=25)
    else:
        def key(point):
            return point["track_id"], point.get("segment_id", "")
        axes = fig.subplots(1, 2, sharex=True)
        end = max(abs(float(s["source_time_s"])) for s in samples)
        scale, unit = ((1e15, "fs") if end < 1e-12 else
                       (1e12, "ps") if end < 1e-9 else (1e9, "ns"))
        track_ids = sorted({s["track_id"] for s in samples})
        numbers = {tid: i for i, tid in enumerate(track_ids)}
        labelled = set()
        for ax, name in zip(axes, ("u", "v")):
            ppt._style_ax(ax, palette)
            ax.set_xlabel(f"Time ({unit})")
            ax.set_ylabel(f"Unwrapped {name} (nm)")
            ax.ticklabel_format(axis="y", useOffset=False)
        for (track_id, _), points in itertools.groupby(sorted(samples, key=key), key=key):
            rows = sorted(points, key=lambda p: p["source_time_s"])
            # Never join samples across an explicit gap or a segment boundary.
            for _, group in itertools.groupby(enumerate(rows), lambda pair: pair[1].get("sequence", pair[0]) - pair[0]):
                part = [s for _, s in group]
                ts = [s["source_time_s"] * scale for s in part]
                index = numbers[track_id]
                for coord, ax in enumerate(axes):
                    ax.plot(ts, [s["unwrapped_m"][coord] * 1e9 for s in part],
                            marker=".", linewidth=1.5, color=f"C{index % 10}",
                            label=f"Track {index + 1}" if track_id not in labelled else None)
                labelled.add(track_id)
        if 0 < len(track_ids) <= 8:
            axes[0].legend(fontsize=9, loc="best")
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


_PREVIEW_VERSION = "fullmag.texture_report_preview.v1"
_SUPPORT_KEYS = ("object_id", "plane", "slice_mode", "slice_coordinate_m", "layer_index",
                 "u_axis", "v_axis", "normal", "discretization", "method_id",
                 "periodic_axes", "roi_bounds_m")
_SERIES = {
    "s_m": ("Along guide", "s", "m"),
    "u_m": ("Across guide", "s", "m"),
    "transmission_power": ("Transmission power", "Hz", "1"),
    "reflection_power": ("Reflection power", "Hz", "1"),
    "relative_phase_shift_rad": ("Relative phase", "Hz", "rad"),
}


def _qualified_source(manifest):
    source, support = manifest.get("source") or {}, manifest.get("support") or {}
    digest = source.get("content_sha256", "")
    return (isinstance(digest, str) and len(digest) == 64
            and all(c in "0123456789abcdefABCDEF" for c in digest)
            and all(isinstance(source.get(k), str) and source[k].strip()
                    for k in ("source_id", "source_kind"))
            and all(isinstance(support.get(k), str) and support[k].strip()
                    for k in ("object_id", "discretization", "method_id"))
            and all(k in support for k in _SUPPORT_KEYS))


def _compatible_sources(primary, other):
    if not _qualified_source(primary) or not _qualified_source(other):
        return False
    a, b = primary["source"], other["source"]
    if any(a.get(k) != b.get(k) for k in ("source_kind", "stage_id", "dataset_id")):
        return False
    same_content = a["content_sha256"].lower() == b["content_sha256"].lower()
    named_dataset = all(isinstance(a.get(k), str) and a[k].strip() for k in ("stage_id", "dataset_id"))
    return (same_content or named_dataset) and primary["support"] == other["support"]


def _preview(manifest):
    preview = manifest.get("report_preview") or {}
    digest = preview.get("settings_sha256", "")
    if (preview.get("schema_version") != _PREVIEW_VERSION or not isinstance(digest, str)
            or len(digest) != 64 or any(c not in "0123456789abcdefABCDEF" for c in digest)):
        raise ValueError("Comparison requires a bounded measurement preview and settings fingerprint")
    for key, limit, methods in (("tracks", 128, ("none", "uniform_record_index")),
                                ("modes", 64, ("none", "prefix"))):
        group = preview.get(key) or {}
        items, count, sampling = group.get("items"), group.get("original_count"), group.get("sampling")
        if (not isinstance(items, list) or type(count) is not int or count < len(items)
                or len(items) > limit or sampling not in methods
                or (count > limit and sampling == "none")):
            raise ValueError("Invalid comparison preview bounds or sampling")
    series, metrics = preview.get("series"), preview.get("metrics")
    if not isinstance(series, list) or len(series) > len(_SERIES) or not isinstance(metrics, list) or len(metrics) > 16:
        raise ValueError("Invalid comparison preview observables")
    seen = set()
    for entry in series:
        key = entry.get("key")
        if key not in _SERIES or key in seen or (entry.get("label"), entry.get("x_unit"), entry.get("y_unit")) != _SERIES[key]:
            raise ValueError("Incompatible comparison observable or units")
        seen.add(key)
        points, count, sampling = entry.get("points"), entry.get("original_count"), entry.get("sampling")
        if (not isinstance(points, list) or len(points) > 128 or type(count) is not int
                or count < len(points) or sampling not in ("none", "uniform_record_index")
                or (count > 128 and sampling == "none")):
            raise ValueError("Invalid comparison series bounds or sampling")
    return preview


def _comparison_keys(preview):
    keys = {("series", s["key"]) for s in preview["series"] if s["points"]}
    keys.update(("metric", m["key"], m["unit"]) for m in preview["metrics"])
    for kind in ("tracks", "modes"):
        if preview[kind]["items"]:
            keys.add((kind,))
    return keys


def _comparison_plots(manifests, previews, palette):
    """Plot independent observations without assuming track or mode identity across runs."""
    figure, _ = ppt._require_matplotlib()
    def axes():
        fig = figure(figsize=(10.2, 4.4), constrained_layout=True)
        ax = fig.subplots()
        ppt._style_ax(ax, palette)
        return fig, ax
    def label(manifest, group):
        return f"{manifest['result_id']} ({group['sampling']}, {len(group['items'])}/{group['original_count']})"
    def finite(value):
        return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value)

    if all(p["tracks"]["items"] for p in previews):
        fig, ax = axes()
        for manifest, preview in zip(manifests, previews):
            group = preview["tracks"]
            rows = group["items"]
            ts = [r["time_s"] * 1e9 for r in rows]
            color = ax.scatter(ts, [r["unwrapped_m"][0] * 1e9 for r in rows], marker="o",
                               label=label(manifest, group) + " · u")
            ax.scatter(ts, [r["unwrapped_m"][1] * 1e9 for r in rows], marker="x",
                       color=color.get_facecolor()[0], label=label(manifest, group) + " · v")
        ax.set(xlabel="Time (ns)", ylabel="Unwrapped position (nm)")
        ax.legend(fontsize=7, loc="best")
        yield "Trajectory comparison", "comparison_trajectory", ppt._finalize_png(fig, palette, 160)
    if all(p["modes"]["items"] for p in previews):
        fig, ax = axes()
        for manifest, preview in zip(manifests, previews):
            group = preview["modes"]
            rows = group["items"]
            ax.scatter([r["frequency_hz"] * 1e-9 for r in rows], [r["m"] for r in rows],
                       label=label(manifest, group))
        ax.set(xlabel="Frequency (GHz)", ylabel="Azimuthal index m")
        ax.legend(fontsize=7, loc="best")
        yield "Mode comparison", "comparison_modes", ppt._finalize_png(fig, palette, 160)
    by_key = [{s["key"]: s for s in p["series"]} for p in previews]
    for key in _SERIES:
        if not all(key in group and group[key]["points"] for group in by_key):
            continue
        heading, x_unit, y_unit = _SERIES[key]
        fig, ax = axes()
        for manifest, group in zip(manifests, by_key):
            series = group[key]
            points = [p for p in series["points"] if finite(p.get("x")) and finite(p.get("y"))]
            ax.scatter([p["x"] for p in points], [p["y"] for p in points],
                       label=f"{manifest['result_id']} ({series['sampling']}, {len(points)}/{series['original_count']})")
        ax.set(xlabel=f"{'Time' if x_unit == 's' else 'Frequency'} ({x_unit})",
               ylabel=f"{heading} ({y_unit})")
        ax.legend(fontsize=7, loc="best")
        yield heading + " comparison", "comparison_" + key, ppt._finalize_png(fig, palette, 160)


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
    previews = []
    observed = {identity}
    if comparisons:
        if (len(comparisons) > 16 or not _qualified_source(manifest)
                or completeness.get("is_complete") is not True):
            raise ValueError("Comparison requires qualified source and measurement support")
        previews.append(_preview({**manifest, "report_preview": spec.get("report_preview")}))
    for ref in comparisons:
        ref_id = ref.get("result_id")
        if not ref_id or ref_id in observed or (ref.get("completeness") or {}).get("is_complete") is not True:
            raise ValueError("Comparison requires distinct, completed result IDs")
        if (not manifest.get("operation") or not manifest.get("algorithm_version")
                or ref.get("operation") != manifest.get("operation")
                or ref.get("algorithm_version") != manifest.get("algorithm_version")):
            raise ValueError("Comparison requires the same operation and algorithm")
        if not _compatible_sources(manifest, ref):
            raise ValueError("Incompatible source kind or measurement support for comparison")
        preview = _preview(ref)
        if preview["settings_sha256"] != previews[0]["settings_sha256"]:
            raise ValueError("Comparison requires matching analysis settings")
        if not (_comparison_keys(previews[0]) & _comparison_keys(preview)):
            raise ValueError("Comparison has no shared measured observable")
        previews.append(preview)
        observed.add(ref_id)
        comparands.append(ref)
    if comparands and not set.intersection(*(_comparison_keys(p) for p in previews)):
        raise ValueError("Selected results have no common measured observable")
    sections = {_SECTIONS.get(s, s) for s in (spec.get("include_sections") or ppt.ALL_SECTIONS_ORDERED)}
    if not sections.issubset(ppt.ALL_SECTIONS_ORDERED):
        raise ValueError("Unknown report section")
    palette = ppt._THEMES[spec.get("theme") or "publication_light"]
    path = ppt._validate_safe_output_path(spec["output_path"], overwrite=bool(spec.get("overwrite")))
    title = str(spec.get("title") or "Magnetic Textures")
    source = manifest.get("source") or {}
    provenance = manifest.get("provenance") or {}
    expected_binding = {
        "result_id": manifest.get("result_id"),
        "result_cache_key": manifest.get("cache_key"),
        **{key: source.get(key) for key in ("source_id", "run_id", "stage_id", "dataset_revision")},
        **{key: provenance.get(key) for key in (
            "requested_execution", "resolved_execution",
            "requested_analysis_device", "resolved_analysis_device")},
    }
    binding = spec.get("provenance_binding")
    if binding is not None:
        if not isinstance(binding, Mapping) or any(
                binding.get(key) != value for key, value in expected_binding.items()):
            raise ValueError("Report provenance does not match the measured result")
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
            **{key: value for key, value in expected_binding.items() if key != "result_id"},
            "provenance": provenance, "python_script": provenance.get("python_script"),
            "source_execution_provenance": summary.get("source_execution_provenance")
                or provenance.get("source_execution_provenance"),
            "comparison_sources": [
                {"result_id": m["result_id"], "cache_key": m.get("cache_key"),
                 "source": m["source"], "provenance": m.get("provenance")}
                for m in comparands
            ],
            "comparison_sampling": [
                {"result_id": m["result_id"], "settings_sha256": p["settings_sha256"],
                 "tracks": {k: p["tracks"][k] for k in ("original_count", "sampling")},
                 "modes": {k: p["modes"][k] for k in ("original_count", "sampling")},
                 "series": [{k: s[k] for k in ("key", "original_count", "sampling")} for s in p["series"]]}
                for m, p in zip([manifest, *comparands], previews)
            ],
            "protocol": summary.get("protocol_provenance"),
            "selected_mode_ids": sorted(selected), "completeness": completeness, "plot_provenance": [],
            "trajectory_track_order": sorted({s["track_id"] for s in samples}),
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
            f"Precision    {lane.get('precision', 'unknown')}      Mode    {lane.get('mode', 'unknown')}",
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
            for point in sorted(samples, key=lambda s: (s["track_id"], s["source_time_s"])):
                first.setdefault(point["track_id"], point)
            tables("equilibrium_topology", "First measurement per track",
                   ["Track", "Time (ns)", "u (nm)", "v (nm)", "Local Q", "Radius (nm)"],
                   [[f"{i}   {tid}", _number(s["source_time_s"], 1e9),
                     *[_number(coord, 1e9) for coord in s["unwrapped_m"][:2]],
                     _number(s.get("q_local")), _number(s.get("radius_m"), 1e9)]
                    for i, (tid, s) in enumerate(first.items(), 1)])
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
        if comparands:
            for heading, slot, graphic in _comparison_plots([manifest, *comparands], previews, palette):
                image(slide("nonlinear_dynamics", heading), graphic, "data_render", slot)
            metric_maps = [{(m["key"], m["unit"]): m for m in p["metrics"]} for p in previews]
            shared = set.intersection(*(set(m) for m in metric_maps))
            rows = []
            for key in sorted(shared):
                for result, values in zip([manifest, *comparands], metric_maps):
                    metric = values[key]
                    rows.append([result["result_id"], metric["label"], metric["unit"], _number(metric["value"])])
            if rows:
                tables("nonlinear_dynamics", "Comparable scalar measurements",
                       ["Result ID", "Observable", "Unit", "Value"], rows)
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
