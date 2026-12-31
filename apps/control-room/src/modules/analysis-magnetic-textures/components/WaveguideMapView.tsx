"use client";

import { useCallback, useContext, useEffect, useRef, useState, type JSX, type KeyboardEvent, type MouseEvent } from "react";
import type { EChartsOption } from "echarts";

import { KernelContext } from "@/kernel/KernelContext";
import { ScientificEChart, type ResolvedChartThemePalette } from "@/shared/charts/ScientificEChart";
import { magneticTexturesStore, useMagneticTexturesSelector } from "../magneticTexturesStore";
import {
  loadWaveguideMap, nearestWaveguideAxisIndex, waveguideAxisIndex, waveguideMapDefinition, waveguideSpectrum, waveguideWindowAt,
  type WaveguideMapData, type WaveguideMapDefinition,
} from "../textureWaveguideMap";
import { nearestTextureTimeIndex } from "../textureTimeCursor";

interface MapViewProps {
  readonly resultId: string;
  readonly cursorTimeS: number | null;
  readonly corePositionM: number | null;
  readonly onTimeSelect: (timeS: number) => void;
}

function MapRequestForm({ resultId }: { readonly resultId: string }): JSX.Element {
  const kernel = useContext(KernelContext);
  const selectedReport = useMagneticTexturesSelector(s => s.reportConfig.resultId);
  const [minNm, setMinNm] = useState("");
  const [maxNm, setMaxNm] = useState("");
  const [equilibrium, setEquilibrium] = useState("");
  const [samples, setSamples] = useState("128");
  const [transverse, setTransverse] = useState("16");
  const [count, setCount] = useState("");
  const [windowSamples, setWindowSamples] = useState("64");
  const [hop, setHop] = useState("32");
  const [start, setStart] = useState("0");
  const [component, setComponent] = useState("z");
  const [direction, setDirection] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = async () => {
    setError(null);
    const previous = magneticTexturesStore.getLastAnalysis();
    if (!kernel?.api || selectedReport !== resultId || previous?.operation !== "waveguide") {
      setError("Select the waveguide result and run its analysis before requesting a map.");
      return;
    }
    const a = Number(minNm), b = Number(maxNm);
    const int = (v: string, lo: number, hi: number) => v.trim() !== "" && Number.isSafeInteger(Number(v)) &&
      Number(v) >= lo && Number(v) <= hi;
    if (!minNm.trim() || !maxNm.trim() || !Number.isFinite(a) || !Number.isFinite(b) || a >= b ||
        !int(equilibrium,0,Number.MAX_SAFE_INTEGER) || !int(samples,2,2048) || !int(transverse,2,256) ||
        !int(start,0,2147483647) || (count.trim() && !int(count,4,4096)) ||
        !int(windowSamples,4,4096) || !int(hop,1,Number(windowSamples)) ||
        Number(equilibrium) < Number(start) ||
        (count.trim() && (Number(equilibrium) >= Number(start)+Number(count) || Number(windowSamples) > Number(count)))) {
      setError("Check the range, reference frame and sampling. Use 2–256 transverse samples, 4–4096 frames and a hop no longer than the window.");
      return;
    }
    setBusy(true);
    try {
      await magneticTexturesStore.runAnalysis(kernel.api, "waveguide", {...previous.parameters, waveguide_map:{
        s_range_m:[a*1e-9,b*1e-9], equilibrium_frame_index:Number(equilibrium),
        s_samples:Number(samples), transverse_samples:Number(transverse), component,
        start_index:Number(start), ...(count.trim() ? {sample_count:Number(count)} : {}),
        window_samples:Number(windowSamples), hop_samples:Number(hop),
        propagation_direction:direction ? Number(direction) : null,
      }}, previous.phasorConvention);
    } catch (e) {setError(e instanceof Error ? e.message : "Could not compute the waveguide map.");}
    finally {setBusy(false);}
  };
  return <details className="fm-magtex-card">
    <summary>Compute an s–t map and local spectra</summary>
    <p>Uses the selected waveguide analysis and its original source. Supply the measured equilibrium frame and physical range.</p>
    <div className="fm-magtex-field-row">
      <label>Start s (nm) <input type="number" step="any" value={minNm} onChange={e=>setMinNm(e.target.value)} /></label>
      <label>End s (nm) <input type="number" step="any" value={maxNm} onChange={e=>setMaxNm(e.target.value)} /></label>
      <label>Equilibrium frame index <input type="number" min="0" step="1" value={equilibrium} onChange={e=>setEquilibrium(e.target.value)} /></label>
      <label>Component <select value={component} onChange={e=>setComponent(e.target.value)}>
        {["x","y","z"].map(v=><option key={v} value={v}>{v}</option>)}
      </select></label>
      <label>Positions <input type="number" min="2" max="2048" value={samples} onChange={e=>setSamples(e.target.value)} /></label>
      <label>Transverse samples <input type="number" min="2" max="256" value={transverse} onChange={e=>setTransverse(e.target.value)} /></label>
      <label>First frame <input type="number" min="0" value={start} onChange={e=>setStart(e.target.value)} /></label>
      <label>Frame count (optional) <input type="number" min="4" max="4096" value={count} onChange={e=>setCount(e.target.value)} /></label>
      <label>Window samples <input type="number" min="4" max={count || "4096"} value={windowSamples} onChange={e=>setWindowSamples(e.target.value)} /></label>
      <label>Hop samples <input type="number" min="1" max={windowSamples || "4096"} value={hop} onChange={e=>setHop(e.target.value)} /></label>
      <label>Declared propagation direction <select value={direction} onChange={e=>setDirection(e.target.value)}>
        <option value="">Unknown</option><option value="1">+s</option><option value="-1">−s</option>
      </select></label>
    </div>
    <button type="button" className="fm-magtex-btn" disabled={busy || !kernel?.api || selectedReport !== resultId}
      onClick={()=>void run()}>{busy ? "Computing…" : "Compute map"}</button>
    {selectedReport !== resultId && <p>Select the waveguide result in Report before recomputing.</p>}
    {error && <p role="alert">{error}</p>}
  </details>;
}

function MapCanvas({ data, timeIndex, positionIndex, windowIndex, corePositionM, onSelect }: {
  readonly data: WaveguideMapData; readonly timeIndex: number; readonly positionIndex: number;
  readonly windowIndex: number | null; readonly corePositionM: number | null; readonly onSelect: (t: number, s: number) => void;
}): JSX.Element {
  const canvas = useRef<HTMLCanvasElement>(null);
  const {times,positions,map,mapValid} = data;
  const [scale, setScale] = useState(0);
  useEffect(() => {
    const element = canvas.current;
    const ctx = element?.getContext("2d");
    if (!element || !ctx) return;
    let max = 0;
    for (let i=0; i<map.length; i++) if (mapValid[i] === 1) max = Math.max(max, Math.abs(map[i]!));
    setScale(max);
    const image = ctx.createImageData(times.length, positions.length);
    const xs = Array.from({length:times.length}, (_,i)=>waveguideAxisIndex(times, i / Math.max(1,times.length-1))!);
    const ys = Array.from({length:positions.length}, (_,i)=>waveguideAxisIndex(positions, 1-i / Math.max(1,positions.length-1))!);
    for (let y=0; y<positions.length; y++) for (let x=0; x<times.length; x++) {
      const index = xs[x]!*positions.length + ys[y]!;
      const pixel = (y*times.length+x)*4;
      if (mapValid[index] !== 1) {
        image.data[pixel]=95; image.data[pixel+1]=102; image.data[pixel+2]=112; image.data[pixel+3]=70;
        continue;
      }
      const v = max ? Math.max(-1,Math.min(1,map[index]!/max)) : 0;
      const end = v < 0 ? [45,105,185] : [205,85,40];
      const q = Math.abs(v);
      image.data[pixel]=Math.round(235+(end[0]!-235)*q);
      image.data[pixel+1]=Math.round(235+(end[1]!-235)*q);
      image.data[pixel+2]=Math.round(235+(end[2]!-235)*q);
      image.data[pixel+3]=255;
    }
    ctx.putImageData(image,0,0);
  }, [times,positions,map,mapValid]);
  const fraction = (axis: Float64Array, i: number) =>
    (axis[i]! - axis[0]!) / (axis[axis.length-1]! - axis[0]! || 1);
  const pointer = (event: MouseEvent<HTMLCanvasElement>) => {
    const rect = event.currentTarget.getBoundingClientRect();
    if (!rect.width || !rect.height) return;
    const t = waveguideAxisIndex(times,(event.clientX-rect.left)/rect.width);
    const s = waveguideAxisIndex(positions,1-(event.clientY-rect.top)/rect.height);
    if (t !== null && s !== null) onSelect(t,s);
  };
  const key = (event: KeyboardEvent<HTMLCanvasElement>) => {
    const offsets: Record<string, readonly [number,number]> = {
      ArrowLeft:[-1,0],ArrowRight:[1,0],ArrowUp:[0,1],ArrowDown:[0,-1],
    };
    const delta = offsets[event.key];
    if (!delta) return;
    event.preventDefault();
    onSelect(Math.max(0,Math.min(times.length-1,timeIndex+delta[0])),
      Math.max(0,Math.min(positions.length-1,positionIndex+delta[1])));
  };
  const w = windowIndex === null ? null : data.definition.windows[windowIndex] ?? null;
  const left = w ? fraction(times,w.start_index)*100 : 0;
  const right = w ? fraction(times,w.end_index_exclusive-1)*100 : 0;
  const coreVisible = corePositionM !== null && Number.isFinite(corePositionM) &&
    corePositionM >= positions[0]! && corePositionM <= positions[positions.length-1]!;
  const coreY = coreVisible ? (1-(corePositionM-positions[0]!) / (positions[positions.length-1]!-positions[0]!))*100 : 0;
  return <>
    <div className="fm-magtex-mono">s (nm) ↑ · t (ns) →</div>
    <div style={{position:"relative",width:"100%",height:280,border:"1px solid var(--fm-border-subtle)"}}>
      <canvas ref={canvas} width={times.length} height={positions.length} tabIndex={0} role="application"
        aria-label="Waveguide space-time map. Left and right change time. Up and down change position."
        onClick={pointer} onKeyDown={key} style={{width:"100%",height:"100%",display:"block",imageRendering:"pixelated"}} />
      <svg viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true"
        style={{position:"absolute",inset:0,width:"100%",height:"100%",pointerEvents:"none"}}>
        {w && <rect x={left} y="0" width={Math.max(0,right-left)} height="100" fill="none"
          stroke="white" strokeWidth="1" strokeDasharray="3 2" vectorEffect="non-scaling-stroke" />}
        <line x1={fraction(times,timeIndex)*100} x2={fraction(times,timeIndex)*100} y1="0" y2="100"
          stroke="black" strokeWidth="1.5" vectorEffect="non-scaling-stroke" />
        <line x1="0" x2="100" y1={(1-fraction(positions,positionIndex))*100}
          y2={(1-fraction(positions,positionIndex))*100} stroke="black" strokeWidth="1.5" vectorEffect="non-scaling-stroke" />
        {coreVisible && <circle cx={fraction(times,timeIndex)*100} cy={coreY} r="1.5"
          fill="white" stroke="black" strokeWidth="1" vectorEffect="non-scaling-stroke" />}
      </svg>
    </div>
    <p className="fm-magtex-card__subtitle">
      t {String(times[0]! * 1e9)}–{String(times[times.length-1]! * 1e9)} ns · s {String(positions[0]! * 1e9)}–{String(positions[positions.length-1]! * 1e9)} nm
      {" · "}Blue − / orange + · |δm| ≤ {scale.toPrecision(3)} · gray denotes invalid samples · circle marks the core when available
    </p>
  </>;
}

function LoadedMap({data, cursorTimeS, corePositionM, onTimeSelect}: {
  readonly data: WaveguideMapData; readonly cursorTimeS: number | null; readonly corePositionM: number | null;
  readonly onTimeSelect: (time: number) => void;
}): JSX.Element {
  const [localTime, setLocalTime] = useState<number | null>(null);
  const [position, setPosition] = useState(0);
  const [followCore, setFollowCore] = useState(true);
  const [chosenWindow, setChosenWindow] = useState<{index:number; timeIndex:number} | null>(null);
  const requestedTime = cursorTimeS ?? localTime ?? data.times[0]!;
  const ti = nearestTextureTimeIndex(Array.from(data.times),requestedTime) ?? 0;
  const displayedCore = cursorTimeS !== null &&
    Math.abs(data.times[ti]! - cursorTimeS) <= Math.max(1e-21, Math.abs(cursorTimeS)*1e-10) ? corePositionM : null;
  const coreIndex = displayedCore === null || displayedCore < data.positions[0]! ||
    displayedCore > data.positions[data.positions.length-1]! ? null : nearestWaveguideAxisIndex(data.positions,displayedCore);
  const si = followCore && coreIndex !== null ? coreIndex : Math.max(0,Math.min(data.positions.length-1,position));
  const time = data.times[ti]!;
  const wi = chosenWindow?.timeIndex === ti ? chosenWindow.index : waveguideWindowAt(data,time);
  const values = wi === null ? null : waveguideSpectrum(data,wi,si);
  const select = useCallback((t: number, s: number, inspectPosition = true, windowIndex: number | null = null) => {
    const next = data.times[t];
    if (next == null) return;
    setLocalTime(next);
    if (inspectPosition) {setPosition(s); setFollowCore(false);}
    setChosenWindow(windowIndex === null ? null : {index:windowIndex,timeIndex:t});
    onTimeSelect(next);
  }, [data,onTimeSelect]);
  const spectrumOption = useCallback((palette: ResolvedChartThemePalette): EChartsOption => ({
    animation:false, backgroundColor:"transparent",
    grid:{left:65,right:18,top:18,bottom:48},
    xAxis:{type:"value",name:"Frequency (GHz)",nameLocation:"middle",nameGap:28,
      axisLabel:{color:palette.textSecondary},splitLine:{lineStyle:{color:palette.borderSubtle}}},
    yAxis:{type:"value",name:"Power per bin (1)",nameLocation:"middle",nameGap:45,
      axisLabel:{color:palette.textSecondary},splitLine:{lineStyle:{color:palette.borderSubtle}}},
    tooltip:{trigger:"axis"},
    series:[{type:"line",name:"Local power",showSymbol:false,connectNulls:false,
      lineStyle:{color:palette.accent,width:2},data:Array.from(data.frequencies,(f,i)=>[f*1e-9,values?.[i] ?? "-"])}],
  }), [data,values]);
  return <>
    <p>Source {data.definition.sourceId} · component {data.definition.component} ·
      {" "}propagation {data.definition.direction === null ? "unknown" : data.definition.direction === 1 ? "+s (declared)" : "−s (declared)"}</p>
    <MapCanvas data={data} timeIndex={ti} positionIndex={si} windowIndex={wi} corePositionM={displayedCore} onSelect={select} />
    {coreIndex !== null && <label><input type="checkbox" checked={followCore}
      onChange={e=>{setFollowCore(e.target.checked); if (!e.target.checked) setPosition(si);}} /> Follow core position</label>}
    <label>Time <input type="range" min="0" max={data.times.length-1} value={ti}
      onChange={e=>select(Number(e.target.value),si,false)} /></label>
    <label>Position <input type="range" min="0" max={data.positions.length-1} value={si}
      onChange={e=>select(ti,Number(e.target.value))} /></label>
    <label>Spectral window <select value={wi === null ? "" : wi}
      onChange={e=>{
        const w = data.definition.windows[Number(e.target.value)];
        if (!w) return;
        const t = nearestTextureTimeIndex(Array.from(data.times),w.center_time_s);
        if (t !== null) select(t,si,false,Number(e.target.value));
      }}>
      {wi === null && <option value="" disabled>No window at cursor</option>}
      {data.definition.windows.map((w,i)=><option key={i} value={i}>Window {i+1} · {(w.center_time_s*1e9).toPrecision(5)} ns</option>)}
    </select></label>
    <p className="fm-magtex-mono">t {(time*1e9).toPrecision(5)} ns · s {(data.positions[si]!*1e9).toPrecision(5)} nm</p>
    {values && values.some(v=>v !== null)
      ? <ScientificEChart ariaLabel="Local waveguide power spectrum" height={240} optionBuilder={spectrumOption} />
      : <p>No valid local spectrum at this time and position.</p>}
    <p className="fm-magtex-card__subtitle">{data.definition.windowFunction} · {data.definition.normalization}</p>
  </>;
}

export function WaveguideMapView({resultId, cursorTimeS, corePositionM, onTimeSelect}: MapViewProps): JSX.Element {
  const kernel = useContext(KernelContext);
  const api = kernel?.api;
  const [definition, setDefinition] = useState<WaveguideMapDefinition | null>(null);
  const [data, setData] = useState<WaveguideMapData | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const controller = useRef<AbortController | null>(null);
  useEffect(() => {
    const abort = new AbortController();
    controller.current = abort;
    if (api) void api.analysis.textures.result(resultId,{signal:abort.signal}).then(manifest => {
      if (abort.signal.aborted) return;
      if (manifest.result_id !== resultId || manifest.summary.operation !== "waveguide")
        throw new Error("Waveguide result identity changed.");
      setDefinition(waveguideMapDefinition(manifest));
    }).catch(e => {if (!abort.signal.aborted) setError(e instanceof Error ? e.message : "Could not read waveguide metadata.");});
    return () => abort.abort();
  }, [api,resultId]);
  const load = async () => {
    const abort = controller.current;
    if (!api || !definition || !abort || abort.signal.aborted) return;
    setError(null); setLoading(true);
    try {
      const measured = await loadWaveguideMap(api,resultId,definition,abort.signal);
      if (!abort.signal.aborted) setData(measured);
    } catch (e) {if (!abort.signal.aborted) setError(e instanceof Error ? e.message : "Could not read waveguide map.");}
    finally {if (!abort.signal.aborted) setLoading(false);}
  };
  if (!api) return <p>Connect to the analysis service to view the waveguide map.</p>;
  return <section className="fm-magtex-card fm-magtex-region" aria-label="Waveguide space-time map and local spectra">
    <h3 className="fm-magtex-card__title">Space–time map and local spectra</h3>
    {error && <p role="alert">{error}</p>}
    {definition && !data && <button type="button" className="fm-magtex-btn" disabled={loading} onClick={()=>void load()}>
      {loading ? "Loading measured blocks…" : "Load measured map and spectra"}
    </button>}
    {data && <LoadedMap data={data} cursorTimeS={cursorTimeS} corePositionM={corePositionM} onTimeSelect={onTimeSelect} />}
    <MapRequestForm resultId={resultId} />
  </section>;
}
