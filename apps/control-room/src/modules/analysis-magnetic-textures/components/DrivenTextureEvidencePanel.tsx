"use client";

import { useContext, useEffect, useRef, useState, type JSX } from "react";
import { KernelContext } from "@/kernel/KernelContext";
import { useAnalysisContextSelector } from "@/kernel/analysis";
import { magneticTexturesStore, useMagneticTexturesSelector } from "../magneticTexturesStore";
import { computeBytesSha256Hex } from "../magneticTexturesReportDownload";
import { textureSourceProof, sameTextureSourceProof } from "../textureSceneBinding";
import { drivenJob, drivenSupportSha256, MAX_DRIVEN_EVIDENCE_BYTES, readDrivenEvidence, type DrivenEvidence, type DrivenSourceBinding } from "../textureDrivenEvidence";

type ResultView = {readonly id:string; readonly summary:Readonly<Record<string,unknown>>; readonly warnings:readonly string[];
  readonly measurementId:string; readonly producer:string; readonly fileSha256:string};
function object(value: unknown): Record<string,unknown> {
  return value && typeof value === "object" && !Array.isArray(value) ? value as Record<string,unknown> : {};
}
function list(value: unknown): unknown[] { return Array.isArray(value) ? value : []; }
function cell(value: unknown): string {
  return value == null || typeof value === "number" && !Number.isFinite(value) ? "Unavailable" : String(value);
}
function ResultTable({caption, columns, rows}: {
  readonly caption:string; readonly columns:readonly string[]; readonly rows:readonly (readonly unknown[])[];
}): JSX.Element {
  return <div className="fm-magtex-table-wrap" role="region" aria-label={caption} tabIndex={0}>
    <table className="fm-magtex-table"><caption>{caption}</caption>
      <thead><tr>{columns.map(c => <th key={c} scope="col">{c}</th>)}</tr></thead>
      <tbody>{rows.slice(0,256).map((row,i) => <tr key={i}>{row.map((v,j) => <td key={j}>{cell(v)}</td>)}</tr>)}</tbody>
    </table>
    {rows.length > 256 && <p>Showing the first 256 of {rows.length} rows.</p>}
  </div>;
}
function MeasuredResult({result}: {readonly result:ResultView}): JSX.Element {
  const cd = object(result.summary.circular_dichroism);
  const rf = object(result.summary.rf_diagnostics);
  const frc = object(result.summary.driven_frc);
  const floquet = object(result.summary.floquet_overlay);
  const frequencies = list(cd.frequencies_hz);
  const frcFrequencies = list(frc.frequencies_hz);
  const plus = list(cd.chi_plus_imag_loss), minus = list(cd.chi_minus_imag_loss), dichroism = list(cd.d_cd);
  const valid = list(cd.valid_mask), power = list(frc.power_p), stability = list(frc.point_stability);
  return <section aria-label="Measured analysis result">
    <p>Result {result.id} · {result.producer} · {result.measurementId}</p>
    <p className="fm-magtex-card__subtitle">Imported file SHA-256 {result.fileSha256}</p>
    {!!frequencies.length && <ResultTable caption="Circular susceptibility, dimensionless M/H"
      columns={["Frequency (Hz)","Loss +","Loss −","Dichroism","Valid"]}
      rows={frequencies.map((f,i) => [f,plus[i],minus[i],dichroism[i],valid[i]])} />}
    {!!Object.keys(rf).length && <ResultTable caption="RF modal diagnostics"
      columns={["Mode","Frequency (Hz)","Q","Effective damping","Lifetime (s)","Energy (J)","ηx","ηy","ηz","Blocked"]}
      rows={Object.entries(rf).map(([id,value]) => {
        const d = object(value), coupling = object(d.rf_coupling);
        return [id,d.frequency_hz,d.Q_factor,d.alpha_eff,d.tau_nu_s,d.modal_energy_j,coupling.eta_x,
          coupling.eta_y,coupling.eta_z,list(d.blocked_observables).join(", ") || "None"];
      })} />}
    {!!frcFrequencies.length && <ResultTable caption="Driven continuation"
      columns={["Frequency (Hz)","Power (dimensionless)","Stability"]}
      rows={frcFrequencies.map((f,i) => [f,power[i],stability[i]])} />}
    {!!list(floquet.points).length && <ResultTable caption="Certified Floquet overlay"
      columns={["Point","Frequency (Hz)","Growth (1/s)","Resolution (1/s)","Stability"]}
      rows={list(floquet.points).map(p => {
        const v = object(p); return [v.point_index,v.frequency_hz,v.max_growth_per_s,v.growth_sign_resolution_per_s,v.classified_stability];
      })} />}
    {!!result.warnings.length && <p role="status">{result.warnings.join(" ")}</p>}
    <details><summary>Result summary and provenance</summary><pre>{JSON.stringify(result.summary,null,2)}</pre></details>
  </section>;
}

function EvidenceControls(): JSX.Element {
  const kernel = useContext(KernelContext);
  const api = kernel?.api;
  const source = useAnalysisContextSelector(s => s.activeSource);
  const owner = useMagneticTexturesSelector(s => s.ownerSourceId);
  const results = useMagneticTexturesSelector(s => s.reportResults);
  const [resultId, setResultId] = useState("");
  const [sourceBinding, setSourceBinding] = useState<{
    id:string; binding:DrivenSourceBinding; requestedSupport:Readonly<Record<string,unknown>> | null;
  } | null>(null);
  const validSource = !!source && source.kind !== "folder-batch" && owner === source.id;
  const resultExists = results.some(r => r.id === resultId) && !!magneticTexturesStore.getAnalysisForResult(resultId);
  const selectedBinding = validSource && resultExists && sourceBinding?.id === resultId ? sourceBinding : null;
  const binding = selectedBinding?.binding ?? null;
  const proof = binding?.proof ?? null;
  const [file, setFile] = useState<File | null>(null);
  const [digest, setDigest] = useState("");
  const [evidence, setEvidence] = useState<DrivenEvidence | null>(null);
  const [confirmed, setConfirmed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<ResultView | null>(null);
  const readGeneration = useRef(0);
  const runController = useRef<AbortController | null>(null);
  useEffect(() => {
    const controller = new AbortController();
    if (api && validSource && resultId && resultExists) {
      void api.analysis.textures.result(resultId, {signal:controller.signal,
        sessionScopeKey:api.getSessionScopeKey() ?? undefined}).then(manifest => {
        if (controller.signal.aborted) return;
        if (manifest.result_id !== resultId) throw new Error("Source result identity changed.");
        const verified = textureSourceProof(manifest);
        if (!verified) throw new Error("This result has no complete source identity.");
        const analysis = magneticTexturesStore.getAnalysisForResult(resultId);
        const objectId = manifest.support.object_id;
        if (!analysis || !objectId || (analysis.objectId && analysis.objectId !== objectId))
          throw new Error("The result has no unambiguous object and support identity.");
        const requestedSupport = analysis.support;
        const supportSha256 = drivenSupportSha256(manifest.support, requestedSupport);
        setSourceBinding({id:resultId,binding:{proof:verified,objectId,supportSha256},requestedSupport});
      }).catch(e => { if (!controller.signal.aborted) setError(e instanceof Error ? e.message : "Could not verify the source."); });
    }
    return () => controller.abort();
  }, [api, validSource, resultId, resultExists]);

  useEffect(() => () => { readGeneration.current += 1; runController.current?.abort(); }, []);

  const verify = async () => {
    const generation = ++readGeneration.current;
    setError(null); setEvidence(null); setConfirmed(false); setResult(null);
    try {
      if (!file || file.size > MAX_DRIVEN_EVIDENCE_BYTES) throw new Error("Choose a JSON file of at most 1 MiB.");
      if (!/^[a-f0-9]{64}$/.test(digest.trim())) throw new Error("Enter the independently obtained lowercase SHA-256.");
      const bytes = new Uint8Array(await file.arrayBuffer());
      const actual = await computeBytesSha256Hex(bytes);
      if (generation !== readGeneration.current) return;
      if (actual !== digest.trim()) throw new Error("File SHA-256 does not match the supplied digest.");
      const parsed = readDrivenEvidence(JSON.parse(new TextDecoder("utf-8", {fatal:true}).decode(bytes)) as unknown);
      setEvidence(parsed);
    } catch (e) {
      if (generation === readGeneration.current) setError(e instanceof Error ? e.message : "Could not read evidence.");
    }
  };

  let compatible = false;
  let incompatibility: string | null = null;
  if (evidence) {
    try { drivenJob(evidence, binding); compatible = true; }
    catch (e) { incompatibility = e instanceof Error ? e.message : "Source binding is unavailable."; }
  }
  const run = async () => {
    if (!api || !evidence || !proof || !binding || !selectedBinding || !confirmed || !validSource || !source) return;
    const controller = new AbortController();
    runController.current = controller;
    setBusy(true); setError(null); setResult(null);
    try {
      const current = magneticTexturesStore.getSnapshot();
      if (current.ownerSourceId !== source.id || !current.reportResults.some(r => r.id === resultId))
        throw new Error("The selected source is no longer active.");
      const job = drivenJob(evidence, binding);
      const parameters = {...job.parameters, object_id:binding.objectId,
        ...(selectedBinding.requestedSupport ? {support:selectedBinding.requestedSupport} : {})};
      await magneticTexturesStore.runAnalysis(api, job.operation, parameters, job.phasor, controller.signal,
        {expectedSourceProof:job.expectedSourceProof,
          validateManifest:manifest => drivenSupportSha256(manifest.support,selectedBinding.requestedSupport) === binding.supportSha256});
      if (controller.signal.aborted) return;
      const after = magneticTexturesStore.getSnapshot();
      const id = magneticTexturesStore.getResultId();
      const matched = after.reportResults.find(r => r.id === id && r.operation === job.operation);
      const submitted = id ? magneticTexturesStore.getAnalysisForResult(id)?.parameters : null;
      // Cached jobs may reuse a result ID. Match the submitted evidence, not a new ID.
      if (!matched || !submitted || !Object.keys(job.parameters).every(k => submitted[k] === job.parameters[k]))
        throw new Error("No matching result was published for this request.");
      const manifest = await api.analysis.textures.result(matched.id, {signal:controller.signal,
        sessionScopeKey:api.getSessionScopeKey() ?? undefined});
      if (controller.signal.aborted) return;
      if (manifest.result_id !== matched.id || !sameTextureSourceProof(proof, textureSourceProof(manifest)) ||
          drivenSupportSha256(manifest.support,selectedBinding.requestedSupport) !== binding.supportSha256)
        throw new Error("Result source identity differs from the selected source.");
      setResult({id:manifest.result_id, summary:manifest.summary, warnings:manifest.warnings,
        measurementId:evidence.kind === "external_probe" ? "" : evidence.measurementId,
        producer:evidence.kind === "external_probe" ? "" : evidence.producer, fileSha256:digest});
    } catch (e) {
      if (!controller.signal.aborted) setError(e instanceof Error ? e.message : "Analysis failed.");
    } finally {
      if (!controller.signal.aborted) setBusy(false);
    }
  };

  return <section className="fm-magtex-card fm-magtex-region" aria-label="Driven response evidence">
    <h3 className="fm-magtex-card__title">Driven response, RF and Floquet evidence</h3>
    <p className="fm-magtex-card__subtitle">Import a measured JSON file and verify its SHA-256. Probe reports from independent runs are shown separately and cannot be attached to this scene.</p>
      <label className="fm-magtex-field-row">Source result
        <select className="fm-magtex-select" value={resultId} disabled={!validSource || busy} onChange={e => {
          setSourceBinding(null); setConfirmed(false); setResult(null); setError(null);
          setResultId(e.target.value);
        }}>
          <option value="">Select a result from this scene</option>
          {validSource && results.filter(r => magneticTexturesStore.getAnalysisForResult(r.id)).map(r =>
            <option key={r.id} value={r.id}>{r.operation} · {r.id}</option>)}
        </select>
      </label>
      {binding && <details><summary>Selected source identity</summary>
        <pre>{JSON.stringify({source_proof:binding.proof,object_id:binding.objectId,support_sha256:binding.supportSha256}, null, 2)}</pre>
      </details>}
    <label className="fm-magtex-field-row">Evidence JSON
      <input type="file" accept=".json,application/json" disabled={busy} onChange={e => {
        readGeneration.current += 1; setFile(e.target.files?.[0] ?? null); setEvidence(null); setConfirmed(false); setResult(null); setError(null);
      }} />
    </label>
    <label className="fm-magtex-field-row">Expected SHA-256
      <input className="fm-magtex-input" value={digest} disabled={busy} onChange={e => {
        readGeneration.current += 1; setDigest(e.target.value.trim()); setEvidence(null); setConfirmed(false); setResult(null); setError(null);
      }} />
    </label>
    <button type="button" className="fm-magtex-btn" disabled={busy || !file || !digest} onClick={() => void verify()}>Verify file</button>
    {evidence?.kind === "external_probe" && <>
      <p role="status">External probe · {(evidence.amplitudeT * 1000).toPrecision(4)} mT · {evidence.status}. These independent runs have no verified scene binding.</p>
      <ul>{evidence.sources.map(s => <li key={s.role}>{s.role}: {s.runId} · {s.storeSha256}</li>)}</ul>
      <div className="fm-magtex-table-wrap" role="region" aria-label="External probe frequencies" tabIndex={0}>
        <table className="fm-magtex-table"><caption>Qualified probe frequencies, first 64</caption>
          <thead><tr><th>Frequency (Hz)</th><th>Dichroism</th></tr></thead>
          <tbody>{evidence.samples.slice(0,64).map((s,i) => <tr key={i}><td>{s.frequencyHz}</td><td>{s.dichroism}</td></tr>)}</tbody>
        </table>
      </div>
      <details><summary>Susceptibility M/H, dimensionless SI</summary>
        <pre>{JSON.stringify(evidence.samples.slice(0,64), null, 2)}</pre>
      </details>
    </>}
    {evidence && evidence.kind !== "external_probe" && <>
      <p>Measurement {evidence.measurementId} · {evidence.producer} · {evidence.kind} · {evidence.phasor}</p>
      {incompatibility && <p role="status">{incompatibility}</p>}
      <label className="fm-magtex-field-row"><input type="checkbox" checked={confirmed} disabled={!compatible || busy}
        onChange={e => setConfirmed(e.target.checked)} /> I confirm these measurements were acquired from this source.</label>
      <button type="button" className="fm-magtex-btn fm-magtex-btn--primary" disabled={!api || !validSource || !compatible || !confirmed || busy}
        onClick={() => void run()}>{busy ? "Analyzing…" : "Analyze bound evidence"}</button>
    </>}
    <details><summary>Scene evidence format and units</summary>
      <p>Use fullmag.texture_driven_evidence.v1 with kind susceptibility, rf or frc, phasor_convention, provenance (producer, measurement_id, source_proof, object_id, support_sha256), and parameters in the worker format. Copy the selected source identity from the result above. A matching identity checks scope and does not establish physical equivalence.</p>
      <p>Susceptibility uses M/H (dimensionless), frequency in Hz, and complex real/imag arrays. RF requires spatial modes, equilibrium and coordinates in m. FRC requires dimensionless power and its definition. Floquet data require matching orbit certificates and source physics provenance. Large fields must be analyzed at their source.</p>
      <p>Evidence is held in this panel only. Reimport it to repeat an analysis when the recipe cannot retain measured arrays.</p>
    </details>
    {error && <p role="alert">{error}</p>}
    {selectedBinding && result && <MeasuredResult result={result} />}
  </section>;
}

export function DrivenTextureEvidencePanel(): JSX.Element {
  const source = useAnalysisContextSelector(s => s.activeSource);
  return <EvidenceControls key={source?.id ?? "no-source"} />;
}
