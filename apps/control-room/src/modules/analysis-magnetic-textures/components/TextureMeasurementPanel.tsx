"use client";

import { useContext, useState, type JSX } from "react";

import { KernelContext } from "@/kernel/KernelContext";
import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import { magneticTexturesStore, useMagneticTexturesSelector } from "../magneticTexturesStore";
import {
  type BicoherenceSource, bicoherenceSignalLabel, bicoherenceSourceParameters,
  branchMeasurementParameters, collectiveMeasurementParameters, coreEnergyMeasurementParameters,
  deltaMMeasurementParameters,
  measurementNumber, measurementRecord, type TextureMeasurementDescriptor,
  type TextureMeasurementKind, type TextureMeasurementResult,
} from "../textureDomainMeasurements";

type SignalChoice = BicoherenceSource | "fixed_cell";

const TITLES: Record<TextureMeasurementKind, string> = {
  bicoherence:"Bicoherence and three-magnon screening",
  collective:"Mean-square displacement and orbit phases",
  branches:"Mode branches and avoided crossings",
  energy_polarity:"Core energy and polarity switches",
};

export function TextureQualificationTable({ result }: { readonly result: TextureMeasurementResult }): JSX.Element {
  const evidence = measurementRecord(result.summary.bicoherence_evidence);
  const candidates = Array.isArray(evidence.candidate_qualifications)
    ? evidence.candidate_qualifications.map(measurementRecord) : [];
  const flag = (v: unknown) => v === true ? "Yes" : v === false ? "No" : "Unavailable";
  const triple = (v: unknown) => Array.isArray(v) ? v.map(measurementNumber).join(" / ") : "Unavailable";
  return <>
    <p className="fm-magtex-card__subtitle">
      Signal {bicoherenceSignalLabel(evidence.signal_kind)}
      {" · "}Drive source {String(measurementRecord(evidence.drive_evidence).source_id ?? "Unavailable")}
      {" · "}Spatial source {String(measurementRecord(evidence.spatial_evidence).source_id ?? "Unavailable")}
      {" · "}Drive qualified {flag(evidence.drive_qualified)}
    </p>
    <div className="fm-magtex-table-wrap" role="region" aria-label="Three-magnon candidate qualifications" tabIndex={0}>
      <table className="fm-magtex-table">
        <caption>Phase-coupled candidates require independent checks of scattering and symmetry. Confirmation does not establish causal coupling.</caption>
        <thead><tr>
          <th>Pump / daughters (Hz)</th><th>Mode overlap</th><th>Angular purity</th>
          <th>Spatial rule</th><th>Drive qualified</th><th>Direct drive</th><th>Confirmed</th>
        </tr></thead>
        <tbody>{candidates.map((c, i) => <tr key={i}>
          <th scope="row">{[c.f_pump_hz, c.f_1_hz, c.f_2_hz].map(measurementNumber).join(" / ")}</th>
          <td>{triple(c.mode_overlap)}</td><td>{triple(c.angular_purity)}</td>
          <td>{flag(c.spatial_rule_satisfied)}</td><td>{flag(c.drive_qualified)}</td>
          <td>{flag(c.direct_drive_detected)}</td><td>{flag(c.confirmed_3ms)}</td>
        </tr>)}</tbody>
      </table>
    </div>
    {!candidates.length && <p className="fm-magtex-card__subtitle">No candidate qualifications in this result.</p>}
  </>;
}

function MeasurementTable({ caption, columns, rows }: {
  readonly caption:string; readonly columns:readonly string[]; readonly rows:readonly (readonly unknown[])[];
}): JSX.Element {
  return <div className="fm-magtex-table-wrap" role="region" aria-label={caption} tabIndex={0}>
    <table className="fm-magtex-table"><caption>{caption}</caption>
      <thead><tr>{columns.map(c => <th key={c} scope="col">{c}</th>)}</tr></thead>
      <tbody>{rows.map((r, i) => <tr key={i}>{r.map((v, j) =>
        <td key={j}>{typeof v === "number" ? measurementNumber(v) : v == null ? "Unavailable" : String(v)}</td>)}</tr>)}</tbody>
    </table>
  </div>;
}

export function TextureSummaryTable({ result }: { readonly result: TextureMeasurementResult }): JSX.Element {
  const msd = measurementRecord(result.summary.msd_analysis);
  const orbit = measurementRecord(result.summary.orbit_phases);
  const branch = measurementRecord(result.summary.branch_tracking);
  const energy = measurementRecord(result.summary.core_energy_polarity);
  const list = (v:unknown): unknown[] => Array.isArray(v) ? v : [];
  const ids = list(orbit.track_ids), polarities = list(orbit.polarities), sources = list(orbit.polarity_sources);
  return <>
    {result.summary.msd_analysis && <>
      <p className="fm-magtex-card__subtitle">Dimension {String(msd.dimension ?? "Unavailable")} ·
        {" "}Independent samples {measurementNumber(msd.independent_sample_count)} ·
        {" "}Motion removal {String(msd.removal_method ?? "Unavailable")}</p>
      <MeasurementTable caption="Diffusion qualification" columns={["Frame", "Qualified", "Exponent", "D (m²/s)", "Uncertainty (m²/s)", "Reason"]}
        rows={["lab", "comoving"].map(f => [f, msd[`${f}_is_diffusive_qualified`], msd[`${f}_scaling_exponent`],
          msd[`${f}_diffusion_m2_s`], msd[`${f}_diffusion_uncertainty_m2_s`], msd[`${f}_reason_code`]])} />
      <details><summary>Diffusion gate and sample counting</summary>
        <pre>{JSON.stringify({gate:msd.gate, independent_count_method:msd.independent_count_method}, null, 2)}</pre>
      </details>
    </>}
    {result.summary.orbit_phases && <MeasurementTable caption="Orbit phase track provenance"
      columns={["Track", "Polarity", "Source"]} rows={ids.map((id, i) => [id, polarities[i], sources[i]])} />}
    {result.summary.branch_tracking && <>
      <p className="fm-magtex-card__subtitle">Mesh {String(branch.mesh_id ?? "Unavailable")} ·
        {" "}Parameter {String(branch.parameter_name ?? "Unavailable")} ({String(branch.parameter_units ?? "Unavailable")})</p>
      <details><summary>Branch source and conventions</summary>
        <pre>{JSON.stringify({source_ids:branch.source_ids, physics_sha256:branch.physics_sha256,
          phasor_convention:branch.phasor_convention, min_subspace_exchange:branch.min_subspace_exchange}, null, 2)}</pre>
      </details>
      <MeasurementTable caption="Avoided crossings" columns={["Lower branch", "Upper branch", "Parameter at minimum", "Gap 2g (Hz)", "Center (Hz)", "Exchange"]}
        rows={list(branch.anticrossings).map(v => {
          const c = measurementRecord(v);
          return [c.branch_low_id,c.branch_high_id,c.parameter_at_min_gap,c.gap_2g_hz,c.center_frequency_hz,c.subspace_exchange_score];
        })} />
      {!list(branch.anticrossings).length && <p>No qualified avoided crossings reported.</p>}
    </>}
    {result.summary.core_energy_polarity && <>
      <p className="fm-magtex-card__subtitle">Track {String(energy.track_id ?? "Unavailable")} ·
        {" "}Source {String(energy.source_id ?? "Unavailable")} · Scope {String(energy.energy_scope ?? "Unavailable")} ·
        {" "}Aperture (m) {measurementNumber(energy.aperture_radius_m)} ·
        {" "}Median cadence (s) {measurementNumber(energy.dt_s)} · Maximum gap (s) {measurementNumber(energy.max_gap_s)}</p>
      <p className="fm-magtex-card__subtitle">V–AV temporal resolution adequate {String(energy.temporal_resolution_adequate_for_vav ?? "Unavailable")}</p>
      <MeasurementTable caption="Polarity-switch energy events"
        columns={["Time (s)", "Polarity before", "Polarity after", "Peak (J)", "Post-switch (J)", "Drop (J)", "Three-core count candidate"]}
        rows={list(energy.switch_events).map(v => {
          const e = measurementRecord(v);
          return [e.switch_time_s,e.polarity_before,e.polarity_after,e.peak_core_energy_j,e.post_switch_core_energy_j,e.energy_drop_j,e.three_core_count_candidate];
        })} />
      {!list(energy.switch_events).length && <p>No polarity switches reported.</p>}
      <details><summary>Energy provenance and warnings</summary>
        <pre>{JSON.stringify({physics_sha256:energy.physics_sha256, energy_components:energy.energy_components,
          nonlocal_energy_partition:energy.nonlocal_energy_partition, warnings:energy.warnings}, null, 2)}</pre>
      </details>
    </>}
  </>;
}

async function readMeasuredBlock(api: ControlRoomApi,
    result: TextureMeasurementResult, descriptor: TextureMeasurementDescriptor): Promise<readonly number[]> {
  if (descriptor.byteLength > 2 * 1024 * 1024) throw new Error("Block exceeds the 2 MiB viewport inspection limit.");
  const response = await api.analysis.textures.block(result.resultId, descriptor.id);
  if (response.status !== "ready") throw new Error("Measured block is unavailable.");
  const data = response.data;
  if (data.dtype !== "f64" || data.shape.length !== descriptor.shape.length ||
      data.shape.some((d, i) => d !== descriptor.shape[i]) ||
      data.values.length !== descriptor.shape.reduce((a, b) => a * b, 1))
    throw new Error("Measured block dimensions changed.");
  return Array.from(data.values);
}

function BlockInspector({ result }: { readonly result: TextureMeasurementResult }): JSX.Element | null {
  const kernel = useContext(KernelContext);
  const [block, setBlock] = useState<{descriptor:TextureMeasurementDescriptor; values:readonly number[]} | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  if (!result.blocks.length) return null;
  const inspect = async (descriptor: TextureMeasurementDescriptor) => {
    setError(null);
    if (!kernel?.api) { setError("Analysis API is unavailable."); return; }
    setLoading(true);
    try { setBlock({descriptor, values:await readMeasuredBlock(kernel.api, result, descriptor)}); }
    catch (e) { setError(e instanceof Error ? e.message : "Could not read measured block."); }
    finally { setLoading(false); }
  };
  return <div className="fm-magtex-card">
    <h4 className="fm-magtex-card__title">Measured arrays</h4>
    {result.blocks.map(d => <button key={d.id} type="button" className="fm-magtex-btn" disabled={loading}
      onClick={() => void inspect(d)}>{d.id} [{d.shape.join(" × ")}] · {d.unit}</button>)}
    {error && <p role="alert">{error}</p>}
    {block && <div className="fm-magtex-table-wrap" role="region" aria-label="Measured array values" tabIndex={0}>
      <table className="fm-magtex-table">
        <caption>{block.descriptor.id} · {block.descriptor.unit} · first {Math.min(100, block.values.length)} values in row-major order</caption>
        <thead><tr><th>Flat index</th><th>Value</th></tr></thead>
        <tbody>{block.values.slice(0, 100).map((v, i) =>
          <tr key={i}><th scope="row">{i}</th><td>{measurementNumber(v)}</td></tr>)}</tbody>
      </table>
    </div>}
  </div>;
}

function MeasuredPlot({ x, ys, labels, xLabel, unit }: { readonly x:readonly number[];
  readonly ys:readonly (readonly number[])[]; readonly labels:readonly string[]; readonly xLabel:string; readonly unit:string;
}): JSX.Element {
  let xMin = Infinity, xMax = -Infinity, yMin = Infinity, yMax = -Infinity;
  for (const v of x) if (Number.isFinite(v)) { xMin = Math.min(xMin, v); xMax = Math.max(xMax, v); }
  for (const row of ys) for (const v of row) if (Number.isFinite(v)) { yMin = Math.min(yMin, v); yMax = Math.max(yMax, v); }
  if (!Number.isFinite(xMin)) xMin = xMax = 0;
  if (!Number.isFinite(yMin)) yMin = yMax = 0;
  const xPx = (v:number) => 62 + 420 * (v - xMin) / (xMax - xMin || 1);
  const yPx = (v:number) => 142 - 120 * (v - yMin) / (yMax - yMin || 1);
  const stride = Math.max(1, Math.ceil(x.length / 1500));
  const lines = ys.map(y => {
    const segments:string[] = []; let points:string[] = [];
    const flush = () => { if (points.length) segments.push(points.join(" ")); points = []; };
    x.forEach((v, i) => {
      if (!Number.isFinite(v) || !Number.isFinite(y[i])) { flush(); return; }
      if (i % stride === 0 || i === x.length - 1) points.push(`${xPx(v)},${yPx(y[i])}`);
    });
    flush(); return segments;
  });
  const colors = ["var(--fm-chart-blue)", "var(--fm-chart-peach)", "var(--fm-chart-green)",
    "var(--fm-chart-mauve)", "var(--fm-chart-red)"];
  return <>
    <svg viewBox="0 0 500 180" role="img" aria-label={`Measured ${labels.join(", ")} (${unit}) versus ${xLabel}`}
      style={{width:"100%", maxWidth:650, color:"var(--fm-text-muted, currentColor)"}}>
      <path d="M62 22 V142 H482" stroke="currentColor" fill="none" />
      <text x="58" y="24" textAnchor="end" fontSize="9" fill="currentColor">{measurementNumber(yMax)}</text>
      <text x="58" y="142" textAnchor="end" fontSize="9" fill="currentColor">{measurementNumber(yMin)}</text>
      <text x="62" y="156" fontSize="9" fill="currentColor">{measurementNumber(xMin)}</text>
      <text x="482" y="156" textAnchor="end" fontSize="9" fill="currentColor">{measurementNumber(xMax)}</text>
      <text x="272" y="172" textAnchor="middle" fontSize="10" fill="currentColor">{xLabel}</text>
      {lines.flatMap((segments, i) => segments.map((points, j) =>
        <polyline key={`${i}-${j}`} points={points} fill="none" stroke={colors[i % colors.length]} strokeWidth="1.5" />))}
    </svg>
    <p className="fm-magtex-card__subtitle">{labels.map((label, i) =>
      <span key={label} style={{color:colors[i % colors.length]}}>{i ? " · " : ""}{label}</span>)} ({unit})
      {stride > 1 && ` · Display stride ${stride} of ${x.length} samples`}</p>
  </>;
}

function CollectiveSpectrum({ result }: { readonly result: TextureMeasurementResult }): JSX.Element | null {
  const kernel = useContext(KernelContext);
  const spectrum = measurementRecord(result.summary.collective_spectrum);
  const frequencies = Array.isArray(spectrum.frequencies_hz) ? spectrum.frequencies_hz : [];
  const vectors = Array.isArray(spectrum.k_vectors_rad_m) ? spectrum.k_vectors_rad_m : [];
  const channels = ["density_power", "longitudinal_power", "transverse_power", "radius_power", "delta_m_power"]
    .filter(id => result.blocks.some(b => b.id === id));
  const [channel, setChannel] = useState(channels[0] ?? "");
  const [kIndex, setKIndex] = useState(0);
  const [series, setSeries] = useState<{x:number[]; y:number[]; unit:string} | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  if (!frequencies.length || !vectors.length || !channels.length) return null;
  const load = async () => {
    setError(null); setSeries(null); setLoading(true);
    try {
      const descriptor = result.blocks.find(b => b.id === channel);
      if (!kernel?.api || !descriptor || descriptor.shape.length !== 2 ||
          descriptor.shape[0] !== vectors.length || descriptor.shape[1] !== frequencies.length ||
          kIndex < 0 || kIndex >= vectors.length ||
          frequencies.some(f => typeof f !== "number" || !Number.isFinite(f)))
        throw new Error("Spectrum coordinates or dimensions are unavailable.");
      const values = await readMeasuredBlock(kernel.api, result, descriptor);
      const points = (frequencies as number[]).map((f,i) => [f, values[kIndex * frequencies.length + i]] as const)
        .sort((a,b) => a[0] - b[0]);
      setSeries({x:points.map(p=>p[0]), y:points.map(p=>p[1]), unit:descriptor.unit});
    } catch (e) { setError(e instanceof Error ? e.message : "Could not read the spectrum."); }
    finally { setLoading(false); }
  };
  return <div className="fm-magtex-card">
    <h4 className="fm-magtex-card__title">Collective spectrum S(k, f)</h4>
    <p>{String(spectrum.kind ?? "Response")}. Magnetization source {String(spectrum.delta_m_provenance ?? "unavailable")}.</p>
    <p className="fm-magtex-card__subtitle">Crystal qualification {String(measurementRecord(spectrum.crystal_qualification).reason ?? "unavailable")}</p>
    <label>Wave vector (rad/m)
      <select value={kIndex} onChange={e => { setKIndex(Number(e.target.value)); setSeries(null); }}>
        {vectors.map((v,i) => <option key={i} value={i}>{Array.isArray(v) ? v.join(", ") : "Unknown"}</option>)}
      </select>
    </label>
    <label>Channel
      <select value={channel} onChange={e => { setChannel(e.target.value); setSeries(null); }}>
        {channels.map(id => <option key={id} value={id}>{id}</option>)}
      </select>
    </label>
    <button type="button" className="fm-magtex-btn" disabled={loading} onClick={() => void load()}>Plot spectrum</button>
    {error && <p role="alert">{error}</p>}
    {series && <MeasuredPlot x={series.x} ys={[series.y]} labels={[channel]} xLabel="Frequency (Hz)" unit={series.unit} />}
  </div>;
}

function MeasuredMagnetizationSeries({ result }: {readonly result:TextureMeasurementResult}): JSX.Element | null {
  const kernel = useContext(KernelContext);
  const meta = measurementRecord(result.summary.delta_m_measurement);
  const frequencies = Array.isArray(meta.frequencies_hz) ? meta.frequencies_hz : [];
  const [index, setIndex] = useState(0);
  const [series, setSeries] = useState<{x:number[]; y:number[]} | null>(null);
  const [error, setError] = useState<string | null>(null);
  const descriptor = result.blocks.find(b => b.id === "delta_m_local_power");
  if (!descriptor || !frequencies.length) return null;
  const load = async () => {
    setError(null); setSeries(null);
    try {
      if (!kernel?.api || descriptor.shape.length !== 2 || descriptor.shape[1] !== frequencies.length ||
          index >= descriptor.shape[0] || frequencies.some(f => typeof f !== "number" || !Number.isFinite(f)))
        throw new Error("Measured magnetization coordinates are unavailable.");
      const values = await readMeasuredBlock(kernel.api, result, descriptor);
      const points = (frequencies as number[]).map((f,i)=>[f,values[index * frequencies.length + i]] as const)
        .sort((a,b)=>a[0]-b[0]);
      setSeries({x:points.map(p=>p[0]), y:points.map(p=>p[1])});
    } catch (e) { setError(e instanceof Error ? e.message : "Could not read measured magnetization."); }
  };
  const region = measurementRecord(meta.region);
  const ids = Array.isArray(region.track_ids) ? region.track_ids.map(String) : ["ROI"];
  return <div className="fm-magtex-card">
    <h4 className="fm-magtex-card__title">Measured magnetization change</h4>
    <p>Source {String(meta.source_id)} · baseline {String(meta.baseline_source_id)} · {String(meta.quadrature)}</p>
    <label>Region <select value={index} onChange={e=>{setIndex(Number(e.target.value)); setSeries(null);}}>
      {ids.map((id,i)=><option key={i} value={i}>{id}</option>)}
    </select></label>
    <button type="button" className="fm-magtex-btn" onClick={()=>void load()}>Plot local power</button>
    {error && <p role="alert">{error}</p>}
    {series && <MeasuredPlot x={series.x} ys={[series.y]} labels={["Local δm power"]} xLabel="Frequency (Hz)" unit="1" />}
  </div>;
}

function CollectiveSeries({ result }: { readonly result: TextureMeasurementResult }): JSX.Element | null {
  const kernel = useContext(KernelContext);
  type SeriesKind = "msd" | "coherence" | "phase";
  const [track, setTrack] = useState(0);
  const [data, setData] = useState<{kind:SeriesKind; x:readonly number[]; ys:readonly (readonly number[])[]; tracks:readonly string[]} | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const hasMsd = !!result.summary.msd_analysis, hasOrbit = !!result.summary.orbit_phases;
  const load = async (selected: SeriesKind) => {
    const api = kernel?.api;
    if (!api) return;
    setError(null); setLoading(true); setData(null);
    const ids = selected === "msd" ? ["msd_lag_times", "msd_lab", "msd_comoving"]
      : selected === "coherence" ? ["orbit_times", "orbit_coherence", "orbit_aligned_coherence"]
      : ["orbit_times", "orbit_lab_phases", "orbit_aligned_phases"];
    try {
      const descriptors = ids.map(id => {
        const d = result.blocks.find(b => b.id === id);
        if (!d) throw new Error(`Missing measured block ${id}.`);
        return d;
      });
      const [x, a, b] = await Promise.all(descriptors.map(d => readMeasuredBlock(api, result, d)));
      const orbit = measurementRecord(result.summary.orbit_phases);
      const tracks = Array.isArray(orbit.track_ids) ? orbit.track_ids.map(String) : [];
      const width = selected === "phase" ? tracks.length : 1;
      if (!width || descriptors[0].shape.length !== 1 || a.length !== x.length * width || b.length !== x.length * width)
        throw new Error("Measured series dimensions do not match.");
      setTrack(0); setData({kind:selected, x, ys:[a,b], tracks});
    } catch (e) { setError(e instanceof Error ? e.message : "Could not read measured series."); }
    finally { setLoading(false); }
  };
  if (!hasMsd && !hasOrbit) return null;
  const width = data?.kind === "phase" ? data.tracks.length : 1;
  const series = data?.ys.map(y => y.filter((_, i) => i % width === track)) ?? [];
  const units = data?.kind === "msd" ? "m²" : data?.kind === "phase" ? "rad" : "1";
  const labels = data?.kind === "msd" ? ["Lab MSD", "Comoving MSD"] :
    data?.kind === "phase" ? ["Lab phase", "Chirality-aligned phase"] : ["Lab coherence", "Chirality-aligned coherence"];
  return <div className="fm-magtex-card">
    <h4 className="fm-magtex-card__title">Measured series</h4>
    {hasMsd && <button className="fm-magtex-btn" disabled={loading} onClick={() => void load("msd")}>Plot MSD</button>}
    {hasOrbit && <>
      <button className="fm-magtex-btn" disabled={loading} onClick={() => void load("coherence")}>Plot coherence</button>
      <button className="fm-magtex-btn" disabled={loading} onClick={() => void load("phase")}>Plot orbit phase</button>
    </>}
    {error && <p role="alert">{error}</p>}
    {data && <>
      {data.kind === "phase" && <label>Track <select value={track} onChange={e => setTrack(Number(e.target.value))}>
        {data.tracks.map((id, i) => <option key={id} value={i}>{id}</option>)}
      </select></label>}
      <MeasuredPlot x={data.x} ys={series} labels={labels} xLabel={data.kind === "msd" ? "Lag (s)" : "Time (s)"} unit={units} />
    </>}
  </div>;
}

function BranchOrEnergySeries({ result, kind }: {readonly result:TextureMeasurementResult;
  readonly kind:"branches" | "energy_polarity"}): JSX.Element {
  const kernel = useContext(KernelContext);
  const [data, setData] = useState<{x:readonly number[]; ys:readonly (readonly number[])[]; labels:readonly string[];
    xLabel:string; unit:string; polarity?:readonly number[]} | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const load = async () => {
    const api = kernel?.api;
    if (!api) return;
    setError(null); setLoading(true);
    try {
      const ids = kind === "branches" ? ["branch_parameters", "branch_frequencies"] :
        ["core_energy_times", "core_energy", "core_polarity"];
      const desc = ids.map(id => {
        const d = result.blocks.find(b => b.id === id);
        if (!d) throw new Error(`Missing measured block ${id}.`);
        return d;
      });
      const values = await Promise.all(desc.map(d => readMeasuredBlock(api, result, d)));
      const [x, y] = values;
      if (desc[0].shape.length !== 1) throw new Error("Invalid measured time or parameter axis.");
      if (kind === "branches") {
        const ids = measurementRecord(result.summary.branch_tracking).branch_ids;
        const names = Array.isArray(ids) ? ids.map(String) : [];
        if (desc[1].shape.length !== 2 || desc[1].shape[0] !== names.length || desc[1].shape[1] !== x.length)
          throw new Error("Branch dimensions do not match the source.");
        const summary = measurementRecord(result.summary.branch_tracking);
        const ys = names.map((_, i) => y.slice(i * x.length, (i + 1) * x.length));
        setData({x, ys, labels:names.map(n => `Branch ${n}`),
          xLabel:`${String(summary.parameter_name ?? "Parameter")} (${String(summary.parameter_units ?? "unspecified unit")})`, unit:"Hz"});
      } else {
        if (desc[1].shape.length !== 1 || desc[2].shape.length !== 1 || y.length !== x.length || values[2].length !== x.length)
          throw new Error("Energy and polarity dimensions do not match the source.");
        setData({x, ys:[y], labels:["Local core energy"], xLabel:"Time (s)", unit:"J", polarity:values[2]});
      }
    } catch (e) { setError(e instanceof Error ? e.message : "Could not read measured series."); }
    finally { setLoading(false); }
  };
  return <div className="fm-magtex-card">
    <h4 className="fm-magtex-card__title">Measured series</h4>
    <button className="fm-magtex-btn" disabled={loading} onClick={() => void load()}>
      {kind === "branches" ? "Plot tracked branches" : "Plot core energy and polarity"}
    </button>
    {error && <p role="alert">{error}</p>}
    {data && <>
      <MeasuredPlot x={data.x} ys={data.ys} labels={data.labels} xLabel={data.xLabel} unit={data.unit} />
      {data.polarity && <MeasuredPlot x={data.x} ys={[data.polarity]} labels={["Polarity"]} xLabel="Time (s)" unit="1" />}
    </>}
  </div>;
}

export function TextureMeasurementPanel({ kind }: { readonly kind: TextureMeasurementKind }): JSX.Element {
  const kernel = useContext(KernelContext);
  const result = useMagneticTexturesSelector(s => s.measurementResults[kind]);
  const focusedTrackId = useMagneticTexturesSelector(s => s.focusedTrackId);
  const objectId = useMagneticTexturesSelector(s => s.spatialSupport?.object_id ?? null);
  const [evidence, setEvidence] = useState("");
  const [signal, setSignal] = useState<SignalChoice>("track_x");
  const [cellX, setCellX] = useState("");
  const [cellY, setCellY] = useState("");
  const [component, setComponent] = useState("x");
  const [fieldInputs, setFieldInputs] = useState({recorded_3ms:"", recorded_readout:""});
  const [gate, setGate] = useState("");
  const [method, setMethod] = useState("drift");
  const [lag, setLag] = useState("0.25");
  const [wavevectors, setWavevectors] = useState("");
  const [primitive, setPrimitive] = useState("");
  const [deltaEnabled, setDeltaEnabled] = useState(false);
  const [deltaText, setDeltaText] = useState("");
  const [group, setGroup] = useState("");
  const [exchange, setExchange] = useState("0.45");
  const [energyGroup, setEnergyGroup] = useState("core_energy");
  const [referenceKind, setReferenceKind] = useState<"current" | "artifact_path" | "saved_run">("current");
  const [referenceId, setReferenceId] = useState("");
  const [referenceStage, setReferenceStage] = useState("");
  const [referenceDataset, setReferenceDataset] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const run = async () => {
    setError(null);
    if (!kernel?.api) { setError("Analysis API is unavailable."); return; }
    setBusy(true);
    try {
      if (kind === "bicoherence") {
        let parameters: Record<string, unknown>;
        if (signal === "fixed_cell") {
          if (!cellX.trim() || !cellY.trim()) throw new Error("Specify both cell indices.");
          parameters = bicoherenceSourceParameters("recorded_readout", JSON.stringify({
            cell_indices_yx:[[Number(cellY), Number(cellX)]],
            readout_weights:[["x", "y", "z"].map(axis => Number(axis === component))],
          }));
        } else {
          const input = signal === "track_x" || signal === "track_y" ? evidence : fieldInputs[signal];
          parameters = bicoherenceSourceParameters(signal, input);
        }
        await magneticTexturesStore.computeBicoherence(kernel.api, {...parameters, ...(objectId ? {object_id:objectId} : {})});
      } else if (kind === "collective") {
        await magneticTexturesStore.runAnalysis(kernel.api, "collective",
          {...collectiveMeasurementParameters(method, Number(lag), evidence, gate, wavevectors, primitive),
            ...(deltaEnabled ? deltaMMeasurementParameters(deltaText,
              referenceKind === "current" ? undefined :
                {kind:referenceKind, id:referenceId, stage:referenceStage, dataset:referenceDataset}) : {}),
            ...(objectId ? {object_id:objectId} : {})});
      } else if (kind === "branches") {
        await magneticTexturesStore.runAnalysis(kernel.api, "classify_modes",
          branchMeasurementParameters(group, Number(exchange), referenceKind === "current" ? undefined :
            {kind:referenceKind, id:referenceId, stage:referenceStage, dataset:referenceDataset}));
      } else {
        await magneticTexturesStore.runAnalysis(kernel.api, "bicoherence_3ms",
          coreEnergyMeasurementParameters(focusedTrackId, energyGroup, referenceKind === "current" ? undefined :
            {kind:referenceKind, id:referenceId, stage:referenceStage, dataset:referenceDataset}));
      }
    } catch (e) { setError(e instanceof Error ? e.message : "Measurement failed."); }
    finally { setBusy(false); }
  };

  return <section className="fm-magtex-card" aria-label={TITLES[kind]}>
    <h3 className="fm-magtex-card__title">{TITLES[kind]}</h3>
    {kind === "bicoherence" && <>
      <label>Signal for bicoherence
        <select value={signal} onChange={e => setSignal(e.target.value as SignalChoice)}>
          <option value="track_x">Track x (m)</option>
          <option value="track_y">Track y (m)</option>
          <option value="fixed_cell">Magnetization at one cell</option>
          <option value="recorded_readout">Weighted magnetization</option>
          <option value="recorded_3ms">Magnetization with spatial hypotheses</option>
        </select>
      </label>
      {signal === "track_x" || signal === "track_y" ? <label>Additional evidence for this trajectory (optional JSON)
        <textarea value={evidence} onChange={e => setEvidence(e.target.value)}
          placeholder="mode_evidence, drive_evidence, drive_signal, drive_frequencies_hz" />
        <span className="fm-magtex-card__subtitle">Screens motion of the selected core. Phase coupling in a trajectory cannot establish magnon scattering.</span>
      </label> : <>
        <p className="fm-magtex-card__subtitle">Uses m and H_drive from the same native FDM history as the selected track. Cell indices start at zero and stay fixed in the lab.</p>
        {signal === "fixed_cell" ? <>
          <label>Cell x <input type="number" step={1} min={0} required value={cellX} onChange={e => setCellX(e.target.value)} /></label>
          <label>Cell y <input type="number" step={1} min={0} required value={cellY} onChange={e => setCellY(e.target.value)} /></label>
          <label>Component
            <select value={component} onChange={e => setComponent(e.target.value)}>
              {["x","y","z"].map(axis => <option value={axis} key={axis}>m_{axis}</option>)}
            </select>
          </label>
        </> : <label>{signal === "recorded_3ms" ? "Readout and mode hypotheses (JSON)" : "Cell indices and weights (JSON)"}
          <textarea value={fieldInputs[signal]} onChange={e => setFieldInputs({...fieldInputs, [signal]:e.target.value})}
            placeholder={'{"cell_indices_yx":[[20,99]], "readout_weights":[[1,0,0]]}'} />
          <span className="fm-magtex-card__subtitle">Use [y, x] indices and one [x, y, z] weight vector per cell.
            {signal === "recorded_3ms" && " Use at least 4 cells on an axisymmetric sample. Add equilibrium_frame_index, helicity (±1) and modes with frequency_hz, m, real and imag vectors per cell."}</span>
        </label>}
      </>}
    </>}
    {kind === "collective" && <>
      <label>Remove collective motion
        <select value={method} onChange={e => setMethod(e.target.value)}>
          {["none", "drift", "rigid", "affine"].map(v => <option key={v} value={v}>{v}</option>)}
        </select>
      </label>
      <label>Maximum lag fraction <input type="number" min="0" max="0.5" step="any" value={lag} onChange={e => setLag(e.target.value)} /></label>
      <label>Wave vectors for S(k, f) (optional JSON, rad/m)
        <textarea value={wavevectors} onChange={e => setWavevectors(e.target.value)}
          placeholder="[[1e7, 0], [0, 1e7]]" />
      </label>
      <label>Primitive crystal vectors (optional JSON, m)
        <textarea value={primitive} onChange={e => setPrimitive(e.target.value)}
          placeholder="[[a_x, a_y], [b_x, b_y]]" />
      </label>
      <p className="fm-magtex-card__subtitle">Periodic classification requires verified PBC, lattice occupancy and a commensurate wave vector.</p>
      <label><input type="checkbox" checked={deltaEnabled} onChange={e => setDeltaEnabled(e.target.checked)} />
        Measure magnetization change from the selected field
      </label>
      {deltaEnabled && <label>Baseline and region (JSON)
        <textarea value={deltaText} onChange={e => setDeltaText(e.target.value)}
          placeholder='{"baseline":"first_frame","region":{"kind":"cores","track_ids":["track_id"],"radius_m":1e-8}}' />
        <span className="fm-magtex-card__subtitle">ROI uses bounds_uv_m [u0,u1,v0,v1]. A reference baseline requires a separate single-frame source.</span>
      </label>}
      <label>Diffusion fit gate (optional JSON)
        <textarea value={gate} onChange={e => setGate(e.target.value)} />
      </label>
      <label>Orbit evidence (optional JSON)
        <textarea value={evidence} onChange={e => setEvidence(e.target.value)}
          placeholder="disk_centers_m and polarities keyed by track ID" />
      </label>
      <p className="fm-magtex-card__subtitle">Orbit phases require measured disk centers and polarity. Diffusion is reported only when the fit gate is satisfied.</p>
    </>}
    {kind === "branches" && <>
      <label>Source mode sweep group <input value={group} onChange={e => setGroup(e.target.value)} /></label>
      <label>Minimum subspace exchange <input type="number" min="0" max="1" step="any" value={exchange}
        onChange={e => setExchange(e.target.value)} /></label>
      <p className="fm-magtex-card__subtitle">Use the group name from the selected modal source. Branches require spatial mode evidence in that source.</p>
    </>}
    {kind === "energy_polarity" && <>
      <label>Core energy group <input value={energyGroup} onChange={e => setEnergyGroup(e.target.value)} /></label>
      <p className="fm-magtex-card__subtitle">
        Selected track {focusedTrackId ?? "Unavailable"} · requires source-labelled local core energy and polarity measurements.
      </p>
    </>}
    {(kind === "branches" || kind === "energy_polarity" ||
      (kind === "collective" && deltaEnabled)) && <>
      <label>Measurement source
        <select value={referenceKind} onChange={e => setReferenceKind(e.target.value as typeof referenceKind)}>
          <option value="current">Current source</option>
          <option value="artifact_path">Reference archive</option>
          <option value="saved_run">Reference saved run</option>
        </select>
      </label>
      {referenceKind !== "current" && <>
        <label>{referenceKind === "artifact_path" ? "Archive path" : "Run ID"}
          <input value={referenceId} onChange={e => setReferenceId(e.target.value)} />
        </label>
        <label>Stage ID (optional)<input value={referenceStage} onChange={e => setReferenceStage(e.target.value)} /></label>
        <label>Dataset ID (optional)<input value={referenceDataset} onChange={e => setReferenceDataset(e.target.value)} /></label>
      </>}
    </>}
    <button type="button" className="fm-magtex-btn" disabled={busy || !kernel?.api}
      data-testid={kind === "bicoherence" ? "magtex-compute-bicoherence-btn" : undefined}
      onClick={() => void run()}>{busy ? "Analyzing…" : `Analyze ${TITLES[kind]}`}</button>
    {error && <p role="alert">{error}</p>}
    {result ? <div key={result.resultId}>
      <p className="fm-magtex-card__subtitle">Result {result.resultId}</p>
      {kind === "bicoherence" ? <TextureQualificationTable result={result} /> : <TextureSummaryTable result={result} />}
      {kind === "collective" && <>
        <CollectiveSeries result={result} />
        <CollectiveSpectrum key={result.resultId} result={result} />
        <MeasuredMagnetizationSeries key={"dm-" + result.resultId} result={result} />
      </>}
      {(kind === "branches" || kind === "energy_polarity") && <BranchOrEnergySeries result={result} kind={kind} />}
      <BlockInspector result={result} />
    </div> : <p className="fm-magtex-card__subtitle">No source-bound measurement loaded.</p>}
  </section>;
}
