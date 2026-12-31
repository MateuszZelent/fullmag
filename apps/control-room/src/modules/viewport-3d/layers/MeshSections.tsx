"use client";

import { useLayoutEffect, useRef, useState } from "react";
import type { Viewport3DTopologyRenderModel } from "../viewport3dRenderModel";
import type { Viewport3DColors } from "../viewport3dTypes";
import { Button } from "@/shared/ui/Button";
import type { MeshSection, Probe, SectionInput, SectionReply } from "./localMeshSection";

type Cut = MeshSection & { quadratic: boolean; generation: string; axis: number; offset: number; owner: string; probe?: Probe };
type Mode = "A" | "B" | "Overlay";

export function useMeshSections(topology: Viewport3DTopologyRenderModel | null | undefined, owner: string, fresh: boolean) {
  const generation = topology?.meshGenerationId ?? topology?.meshTopologyHash;
  const [a, setA] = useState<Cut>();
  const [b, setB] = useState<Cut>();
  const [mode, show] = useState<Mode>("Overlay");
  const [error, fail] = useState("");
  const [pending, setPending] = useState(false);
  const current = useRef<Worker | null>(null);
  const before = a?.owner === owner ? a : undefined;
  const after = b?.owner === owner && b.generation === generation ? b : undefined;
  function cancel() {
    current.current?.terminate();
    current.current = null;
    setPending(false);
  }
  useLayoutEffect(() => {
    return () => {
      current.current?.terminate();
      current.current = null;
      setPending(false);
    };
  }, [owner, generation, fresh]);

  function build(axis: number, offset: number, compare: boolean, probe?: Probe) {
    const data = topology?.sectionCells;
    if (!fresh || !data || !generation || !topology) return;
    cancel();
    fail("");
    try {
      const job = new Worker(new URL("./localMeshSectionWorker.ts", import.meta.url),
        { type: "module", name: "fullmag-local-mesh-section" });
      current.current = job;
      setPending(true);
      job.onmessage = ({ data }: MessageEvent<SectionReply>) => {
        if (job !== current.current) return;
        cancel();
        if ("error" in data) { fail(data.error); return; }
        if (data.probeError) { fail(data.probeError); return; }
        const cut = { ...data, generation, owner, axis, offset, probe, quadratic: Boolean(topology.quadraticGeometry) };
        if (compare) { setB(cut); show("Overlay"); }
        else { setA(cut); setB(undefined); show("A"); }
      };
      job.onerror = job.onmessageerror = () => {
        if (job === current.current) { cancel(); fail("Section worker failed. Previous cut retained."); }
      };
      // The render model keeps ownership of its buffers. Never transfer them.
      job.postMessage({ axis, offset, positions: data.positions ?? topology.positions, nodes: data.cellNodes ?? data.indices,
        quadraticGeometry: topology.quadraticGeometry,
        offsets: data.cellOffsets, types: data.cellTypes, probe,
        markers: probe ? data.cellMarkers ?? data.elementMarkers : undefined } satisfies SectionInput);
    } catch {
      cancel();
      fail("Cannot start section worker. Previous cut retained.");
    }
  }
  return { before, after, mode, show, pending, error, generation, build, cancel,
    clear: () => { cancel(); setA(undefined); setB(undefined); fail(""); },
    quadratic: Boolean(topology?.quadraticGeometry),
    stale: !fresh && Boolean(generation && topology?.sectionCells),
    available: Boolean(fresh && generation && topology?.sectionCells) };
}

type Sections = ReturnType<typeof useMeshSections>;

export function SectionControls({ cuts, center }: {
  cuts: Sections; center: readonly number[];
}) {
  const [axis, setAxis] = useState(2);
  const [probe, setProbe] = useState(false);
  const [coords, setCoords] = useState<number[]>([]);
  const [scan, setScan] = useState<Probe["scan"]>();
  function toggle() {
    setProbe(!probe);
    if (probe) {
      setScan(undefined);
      return;
    }
    const c = center.map(v => Number((v*1e9).toPrecision(8)));
    const values = [...c,...c];
    values[axis] -= 50;
    values[axis+3] += 50;
    setCoords(values);
  }
  const line = probe ? { start:coords.slice(0,3).map(v => v*1e-9), end:coords.slice(3).map(v => v*1e-9), scan } : undefined;
  const { before, after, pending, generation } = cuts;
  return <div className="flex flex-wrap items-center gap-2">
    {cuts.quadratic && <span role="status">Q2 · Eight subdivisions per face edge for display. Probes follow curved faces.</span>}
    <label>Section normal <select value={axis} onChange={e => setAxis(Number(e.target.value))}>
      {["X","Y","Z"].map((s,i) => <option key={s} value={i}>{s}</option>)}
    </select></label>
    <label><input type="checkbox" checked={probe} onChange={toggle} /> Line probe</label>
    {probe && <div className="grid w-full grid-cols-3 gap-1">
      {coords.map((value,i) => <label key={i}>{i < 3 ? "From " : "To "}{"XYZ"[i%3]} (nm)
        <input type="number" step="any" className="w-full rounded border bg-transparent px-1"
          value={Number.isFinite(value) ? value : ""} onChange={e => setCoords(
            coords.map((n,j) => i === j ? e.target.valueAsNumber : n))} />
      </label>)}
    </div>}
    {probe && <label><input type="checkbox" checked={Boolean(scan)} onChange={event => {
      setScan(event.target.checked ? { axis:(axis+1)%3, span:20e-9, count:5, marker:1 } : undefined);
    }} /> Scan for minimum thickness</label>}
    {probe && scan && <fieldset className="grid w-full grid-cols-2 gap-1">
      <legend>Parallel probes</legend>
      <label>Shift along <select value={scan.axis} onChange={e => setScan({ ...scan, axis:Number(e.target.value) })}>
        {["X","Y","Z"].map((s,i) => <option key={s} value={i}>{s}</option>)}
      </select></label>
      <label>Span (nm)<input type="number" step="any" min="0" className="w-full rounded border bg-transparent px-1"
        value={Number.isFinite(scan.span) ? Number((scan.span*1e9).toPrecision(12)) : ""}
        onChange={e => setScan({ ...scan, span:e.target.valueAsNumber*1e-9 })} /></label>
      <label>Probes<input type="number" min="3" max="33" step="2" className="w-full rounded border bg-transparent px-1"
        value={Number.isFinite(scan.count) ? scan.count : ""}
        onChange={e => setScan({ ...scan, count:e.target.valueAsNumber })} /></label>
      <label>Marker (0 for air)<input type="number" min="0" step="1" className="w-full rounded border bg-transparent px-1"
        value={Number.isFinite(scan.marker) ? scan.marker : ""}
        onChange={e => setScan({ ...scan, marker:e.target.valueAsNumber })} /></label>
      <p className="col-span-2">Use a probe normal to the wall. Only complete intervals count.</p>
    </fieldset>}
    <Button size="sm" type="button" disabled={!cuts.available || pending || (probe && coords.some(n => !Number.isFinite(n)))}
      onClick={() => cuts.build(axis,center[axis],false,line)}>{before ? "Replace A" : "Pin section A"}</Button>
    {before && <>
      <Button size="sm" type="button"
        disabled={!cuts.available || pending || generation === before.generation}
        onClick={() => cuts.build(before.axis,before.offset,true,before.probe)}>Compare B</Button>
      <span>A · {"XYZ"[before.axis]} = {(before.offset*1e9).toPrecision(5)} nm · {before.cells} cells
        {" · "}{before.quadratic ? "Q2" : "Linear"} · {before.generation}{before.generation !== generation && " (previous)"}</span>
      {after && <>
        <span>B · {after.cells} cells · {after.quadratic ? "Q2" : "Linear"} · {after.generation}</span>
        <label>Show <select value={cuts.mode} onChange={e => cuts.show(e.target.value as Mode)}>
          {["A","B","Overlay"].map(m => <option key={m}>{m}</option>)}
        </select></label>
      </>}
      <Button type="button" size="sm" onClick={cuts.clear}>Clear sections</Button>
    </>}
    {[before, after].map((cut,i) => cut?.probe && <div className="w-full" key={i}>
      <strong>{i ? "B" : "A"} · Probe</strong>
      {cut.minimum && cut.probe.scan && <div>
        <p>Marker {cut.probe.scan.marker} · {cut.minimum.measured}/{cut.minimum.count} probes with a full interval
          {" · "}{cut.minimum.clipped} clipped intervals</p>
        {cut.minimum.best ? <p>Sampled minimum {(cut.minimum.best.length*1e9).toPrecision(5)} nm
          {" · "}{cut.minimum.best.cells} cells · {"XYZ"[cut.probe.scan.axis]} shift {(cut.minimum.best.offset*1e9).toPrecision(4)} nm</p>
          : <p>No complete interval. Check the marker or extend the probe.</p>}
      </div>}
      {cut.runs && <ol className="max-h-24 overflow-auto">
        {cut.runs.map((r,j) => <li key={j}>{r.marker === null ? "Outside" : r.marker === 0 ? "Air" : "Marker " + r.marker}
          {" · "}{(r.length*1e9).toPrecision(5)} nm · {r.cells} cells</li>)}
      </ol>}
    </div>)}
    {pending && <Button type="button" size="sm" onClick={cuts.cancel}>Cancel cut</Button>}
    {!cuts.available && <span>{cuts.stale
      ? "Wait for the current mesh or rebuild it to measure this selection."
      : "Build a volume mesh to cut a section."}</span>}
    {cuts.error && <span role="alert">{cuts.error}</span>}
  </div>;
}

function Segments({ cut, color }: { cut: Cut; color: Viewport3DColors["accent"] }) {
  const best = cut.minimum?.best;
  const probe = cut.probe
    ? Float32Array.from(best ? [...best.start, ...best.end] : [...cut.probe.start, ...cut.probe.end]) : null;
  return <><lineSegments renderOrder={1100} userData={{ meshRuleZone: true }}>
    <bufferGeometry>
      <bufferAttribute attach="attributes-position" args={[cut.lines,3]} />
    </bufferGeometry>
    <lineBasicMaterial color={color} transparent opacity={.88} depthTest={false} depthWrite={false} />
  </lineSegments>
    {probe && <lineSegments renderOrder={1101} userData={{ meshRuleZone: true }}>
      <bufferGeometry><bufferAttribute attach="attributes-position" args={[probe,3]} /></bufferGeometry>
      <lineBasicMaterial color={color} depthTest={false} depthWrite={false} transparent />
    </lineSegments>}
  </>;
}

export function SectionLines({ cuts, colors }: { cuts: Sections; colors: Viewport3DColors }) {
  return <>
    {cuts.before && (!cuts.after || cuts.mode !== "B") && <Segments cut={cuts.before} color={colors.accent} />}
    {cuts.after && cuts.mode !== "A" && <Segments cut={cuts.after} color={colors.field} />}
  </>;
}
