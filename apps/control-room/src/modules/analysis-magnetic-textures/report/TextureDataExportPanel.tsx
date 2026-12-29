"use client";

import { useContext, useEffect, useMemo, useRef, useState } from "react";
import { Download } from "lucide-react";
import { KernelContext } from "@/kernel/KernelContext";
import type { TextureResultManifestResourceV2 } from "@/kernel/api/apiTypes";

import {
  buildMagneticTexturesPythonScript, exportTexturesDatasetToJson, exportTracksToCsv, triggerBrowserBlobDownload,
} from "../magneticTexturesModel";
import { magneticTexturesStore, useMagneticTexturesSelector } from "../magneticTexturesStore";
import {
  buildTextureVectorPlot, rasterizeTexturePlot, selectTextureExportData, TEXTURE_PLOT_OPTIONS,
  type TexturePlotKind,
} from "./textureDataExport";
import { exportTextureBlocksZarr, MAX_ZARR_EXPORT_BYTES } from "./textureZarrExport";

function downloadText(text: string, type: string, name: string) {
  triggerBrowserBlobDownload(new Blob([text], {type}), name);
}

export function TextureDataExportPanel() {
  const state = useMagneticTexturesSelector(s => s);
  const resultId = magneticTexturesStore.getResultId();
  return <TextureDataExportControls key={JSON.stringify([state.ownerSourceId, resultId])} resultId={resultId} />;
}

function TextureDataExportControls({resultId}: {resultId: string | null}) {
  const state = useMagneticTexturesSelector(s => s);
  const kernel = useContext(KernelContext);
  const [catalog, setCatalog] = useState<TextureResultManifestResourceV2 | null>(null);
  const [blockIds, setBlockIds] = useState<readonly string[]>([]);
  const [zarrBusy, setZarrBusy] = useState(false);
  const transfer = useRef<AbortController | null>(null);
  useEffect(() => () => transfer.current?.abort(), []);
  const [ids, setIds] = useState<readonly string[]>(() =>
    state.selectedTrackIds.filter(id => state.tracks.some(track => track.trackId === id)));
  const [kind, setKind] = useState<TexturePlotKind>("trajectory");
  const [error, setError] = useState<string | null>(null);
  const [edited, setEdited] = useState<{base: string; text: string} | null>(null);
  const [copied, setCopied] = useState(false);
  const [rendering, setRendering] = useState(false);
  const selected = useMemo(() => selectTextureExportData(state.tracks, state.events, ids), [state.tracks,state.events,ids]);
  const selectedIds = useMemo(() => selected.tracks.map(track => track.trackId), [selected.tracks]);
  const plot = useMemo(() => buildTextureVectorPlot(selected.tracks, kind, state.reportConfig.theme),
    [selected.tracks,kind,state.reportConfig.theme]);
  const analysisMatches = Boolean(resultId && state.reportConfig.resultId === resultId);
  const analysis = analysisMatches ? magneticTexturesStore.getLastAnalysis() : null;
  const python = useMemo(() => buildMagneticTexturesPythonScript({
    sourceLabel:state.sourceDatasetLabel, classifier:state.classifierConfig,
    reportTheme:state.reportConfig.theme, outputPptxFilename:state.reportConfig.outputFilename,
    analysis, plotKind:kind, selectedModeIds:state.selectedModeId ? [state.selectedModeId] : [],
    ...(state.tracks.length ? {selectedTrackIds:selectedIds} : {}), sections:state.reportConfig.includeSections,
  }), [state.sourceDatasetLabel,state.classifierConfig,state.reportConfig,state.selectedModeId,state.tracks.length,analysis,selectedIds,kind]);
  const script = edited?.base === python ? edited.text : python;
  const hasTracks = selected.tracks.length > 0;
  const canScript = Boolean(analysis && (!state.tracks.length || hasTracks));
  const toggle = (id: string) => setIds(current => current.includes(id) ? current.filter(v => v !== id) : [...current,id]);

  const exportPng = async () => {
    if (!plot.svg || rendering) return;
    setRendering(true); setError(null);
    try {
      const png = await rasterizeTexturePlot(plot.svg);
      triggerBrowserBlobDownload(png, `magnetic_texture_${kind}.png`);
    } catch (e) { setError(e instanceof Error ? e.message : "PNG export failed."); }
    finally { setRendering(false); }
  };
  const loadCatalog = async () => {
    if (!kernel?.api || !resultId || zarrBusy) return;
    transfer.current?.abort();
    const controller = new AbortController();
    transfer.current = controller;
    setZarrBusy(true); setError(null);
    try {
      const manifest = await kernel.api.analysis.textures.result(resultId, {signal:controller.signal});
      if (manifest.result_id !== resultId) throw new Error("Result identity changed.");
      if (!controller.signal.aborted) { setCatalog(manifest); setBlockIds([]); }
    } catch (e) {
      if (!controller.signal.aborted) setError(e instanceof Error ? e.message : "Map catalog could not be loaded.");
    } finally { if (!controller.signal.aborted) setZarrBusy(false); }
  };
  const exportZarr = async () => {
    if (!kernel?.api || !catalog || !resultId || catalog.result_id !== resultId || zarrBusy) return;
    transfer.current?.abort();
    const controller = new AbortController();
    transfer.current = controller;
    setZarrBusy(true); setError(null);
    try {
      const blob = await exportTextureBlocksZarr(catalog, blockIds, async id => {
        if (controller.signal.aborted) throw new Error("Export cancelled.");
        const block = await kernel.api.analysis.textures.block(resultId, id, {signal:controller.signal});
        if (block.status !== "ready") throw new Error(`Block ${id} is unavailable.`);
        return block.data;
      });
      if (!controller.signal.aborted) triggerBrowserBlobDownload(blob, "magnetic_texture_maps.zarr.zip");
    } catch (e) {
      if (!controller.signal.aborted) setError(e instanceof Error ? e.message : "Zarr export failed.");
    } finally { if (!controller.signal.aborted) setZarrBusy(false); }
  };
  const selectedBytes = catalog?.blocks.filter(b => blockIds.includes(b.block_id)).reduce((n,b) => n + b.byte_length, 0) ?? 0;
  const copy = async () => {
    setError(null);
    try {
      if (!navigator.clipboard) throw new Error("Clipboard is unavailable. Download the Python file instead.");
      await navigator.clipboard.writeText(script);
      setCopied(true);
    } catch (e) { setError(e instanceof Error ? e.message : "Copy failed."); }
  };

  return <section className="fm-magtex-card fm-magtex-region" aria-label="Scientific data export">
    <h3 className="fm-magtex-card__title">Scientific data export</h3>
    <p className="fm-magtex-card__subtitle">
      Loaded source · {state.sourceDatasetLabel} · {resultId ?? "live / no saved result"}. Data use SI units.
      Source-level invariants and analysis parameters describe the full result. Trajectories use local u/v coordinates.
    </p>
    <fieldset>
      <legend>Tracks to export ({selected.tracks.length} of {state.tracks.length})</legend>
      <div style={{display:"flex", gap:"var(--fm-space-1-5)"}}>
        <button type="button" className="fm-magtex-btn" onClick={() => setIds(state.tracks.map(t=>t.trackId))}>Select all</button>
        <button type="button" className="fm-magtex-btn" onClick={() => setIds([])}>Clear</button>
      </div>
      <div style={{maxHeight:160,overflowY:"auto"}}>
        {state.tracks.map(track => <label key={track.trackId} style={{display:"block"}}>
          <input type="checkbox" checked={ids.includes(track.trackId)} onChange={() => toggle(track.trackId)} /> {track.label} · {track.trackId}
        </label>)}
      </div>
      {!state.tracks.length && <p>No measured tracks are loaded.</p>}
    </fieldset>
    <div style={{display:"flex",gap:"var(--fm-space-1-5)",flexWrap:"wrap"}}>
      <button type="button" className="fm-magtex-btn" disabled={!hasTracks} onClick={() =>
        downloadText(exportTracksToCsv(selected.tracks, state.spatialSupport), "text/csv;charset=utf-8", "magnetic_texture_tracks_si.csv")}>
        <Download size={12} /> CSV (SI)
      </button>
      <button type="button" className="fm-magtex-btn" disabled={!hasTracks} onClick={() =>
        downloadText(exportTexturesDatasetToJson({sourceLabel:state.sourceDatasetLabel,resultId,
          selectedTrackIds:selectedIds,spatialSupport:state.spatialSupport,ownerSourceId:state.ownerSourceId,invariants:state.invariants,tracks:selected.tracks,
          events:selected.events,provenance:state.provenance}), "application/json;charset=utf-8", "magnetic_texture_analysis.json")}>
        <Download size={12} /> JSON
      </button>
    </div>
    <label>Plot <select className="fm-magtex-select" value={kind} onChange={e => setKind(e.target.value as TexturePlotKind)}>
      {TEXTURE_PLOT_OPTIONS.map(option => <option key={option.id} value={option.id}>{option.label}</option>)}
    </select></label>
    <label>Theme <select className="fm-magtex-select" value={state.reportConfig.theme} onChange={e =>
      magneticTexturesStore.patchReportConfig({theme:e.target.value as typeof state.reportConfig.theme})}>
      <option value="publication_light">Publication light</option>
      <option value="presentation_dark">Presentation dark</option>
    </select></label>
    {plot.svg ? <div aria-label="Measured plot preview" style={{overflowX:"auto"}} dangerouslySetInnerHTML={{__html:plot.svg}} /> : null}
    {plot.reason && <p role="status">{plot.reason}</p>}
    {plot.omittedPoints > 0 && <p>{plot.omittedPoints} samples lack finite values for this plot and are omitted.</p>}
    <div style={{display:"flex",gap:"var(--fm-space-1-5)"}}>
      <button type="button" className="fm-magtex-btn" disabled={!plot.svg} onClick={() =>
        plot.svg && downloadText(plot.svg, "image/svg+xml;charset=utf-8", `magnetic_texture_${kind}.svg`)}>SVG</button>
      <button type="button" className="fm-magtex-btn" disabled={!plot.svg || rendering} onClick={() => void exportPng()}>PNG</button>
    </div>
    <h4>Numerical maps</h4>
    <p>Export selected full-result blocks as Zarr v2 ZIP. Track selection does not subset map blocks.
      Browser exports are limited to 128 MiB. Use --maps-zarr in the Python workflow for larger maps.</p>
    <button type="button" className="fm-magtex-btn" disabled={!kernel?.api || !resultId || zarrBusy}
      onClick={() => void loadCatalog()}>Load map catalog</button>
    {catalog && <>
      {!catalog.blocks.length && <p>No numerical blocks are available for this result.</p>}
      <fieldset><legend>Map blocks</legend>
        <div style={{maxHeight:160,overflowY:"auto"}}>
          {catalog.blocks.map(block => <label key={block.block_id} style={{display:"block"}}>
            <input type="checkbox" checked={blockIds.includes(block.block_id)} onChange={() =>
              setBlockIds(current => current.includes(block.block_id) ? current.filter(id => id !== block.block_id) : [...current,block.block_id])} />
            {" "}{block.block_id} · {block.unit} · {block.shape.join(" × ")}
          </label>)}
        </div>
      </fieldset>
      {selectedBytes > MAX_ZARR_EXPORT_BYTES && <p role="status">Selected maps exceed the browser limit.</p>}
      <button type="button" className="fm-magtex-btn" disabled={!blockIds.length || selectedBytes > MAX_ZARR_EXPORT_BYTES || zarrBusy}
        onClick={() => void exportZarr()}>Download Zarr ZIP</button>
    </>}
    <h4>Editable Python workflow</h4>
    {!analysis && <p role="status">Select the loaded saved result to export its reproducible analysis. Live-only data require a saved source.</p>}
    {analysis && <p>The script requires the original source path. Selected tracks filter exported data. Result summaries retain their full scope. Use --output-csv or --plot to export from Python. Plotting requires matplotlib.</p>}
    {analysis && <>
      <textarea className="fm-magtex-code" aria-label="Edit Python workflow" data-testid="magtex-python-script-preview"
        value={script} onChange={e => { setEdited({base:python,text:e.target.value}); setCopied(false); }} rows={12} />
      <div style={{display:"flex",gap:"var(--fm-space-1-5)"}}>
        <button type="button" className="fm-magtex-btn" data-testid="magtex-copy-python-btn" disabled={!canScript}
          onClick={() => void copy()}>{copied ? "Copied" : "Copy Python"}</button>
        <button type="button" className="fm-magtex-btn" disabled={!canScript} onClick={() =>
          downloadText(script, "text/x-python;charset=utf-8", "magnetic_textures_workflow.py")}>Download .py</button>
      </div>
    </>}
    {error && <p role="alert">{error}</p>}
  </section>;
}
