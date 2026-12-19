"use client";

import { useEffect, useRef, useState } from "react";
import type { Viewport3DTopologyRenderModel } from "../viewport3dRenderModel";
import type { Viewport3DColors } from "../viewport3dTypes";
import { Button } from "@/shared/ui/Button";
import type { MeshSection, Probe, SectionInput, SectionReply } from "./localMeshSection";

type Cut = MeshSection & { generation: string; axis: number; offset: number; owner: string; probe?: Probe };
type Mode = "A" | "B" | "Overlay";

export function useMeshSections(topology: Viewport3DTopologyRenderModel | null | undefined, owner: string) {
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
  useEffect(() => {
    return () => {
      current.current?.terminate();
      current.current = null;
      setPending(false);
    };
  }, [owner, generation]);

  function build(axis: number, offset: number, compare: boolean, probe?: Probe) {
    const data = topology?.sectionCells;
    if (!data || !generation || !topology) return;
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
        const cut = { ...data, generation, owner, axis, offset, probe };
        if (compare) { setB(cut); show("Overlay"); }
        else { setA(cut); setB(undefined); show("A"); }
      };
      job.onerror = job.onmessageerror = () => {
        if (job === current.current) { cancel(); fail("Section worker failed. Previous cut retained."); }
      };
      // The render model keeps ownership of its buffers. Never transfer them.
      job.postMessage({ axis, offset, positions: topology.positions, nodes: data.cellNodes ?? data.indices,
        offsets: data.cellOffsets, types: data.cellTypes, probe,
        markers: probe ? data.cellMarkers ?? data.elementMarkers : undefined } satisfies SectionInput);
    } catch {
      cancel();
      fail("Cannot start section worker. Previous cut retained.");
    }
  }
  return { before, after, mode, show, pending, error, generation, build, cancel,
    clear: () => { cancel(); setA(undefined); setB(undefined); fail(""); },
    available: Boolean(generation && topology?.sectionCells) };
}

type Sections = ReturnType<typeof useMeshSections>;

export function SectionControls({ cuts, center, stale }: {
  cuts: Sections; center: readonly number[]; stale: boolean;
}) {
  const [axis, setAxis] = useState(2);
  const [probe, setProbe] = useState(false);
  const [coords, setCoords] = useState<number[]>([]);
  function toggle() {
    setProbe(!probe);
    if (probe) return;
    const c = center.map(v => Number((v*1e9).toPrecision(8)));
    const values = [...c,...c];
    values[axis] -= 50;
    values[axis+3] += 50;
    setCoords(values);
  }
  const line = probe ? { start:coords.slice(0,3).map(v => v*1e-9), end:coords.slice(3).map(v => v*1e-9) } : undefined;
  const { before, after, pending, generation } = cuts;
  return <div className="flex flex-wrap items-center gap-2">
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
    <Button size="sm" type="button" disabled={!cuts.available || pending || (probe && coords.some(n => !Number.isFinite(n)))}
      onClick={() => cuts.build(axis,center[axis],false,line)}>{before ? "Replace A" : "Pin section A"}</Button>
    {before && <>
      <Button size="sm" type="button"
        disabled={!cuts.available || pending || generation === before.generation || stale}
        onClick={() => cuts.build(before.axis,before.offset,true,before.probe)}>Compare B</Button>
      <span>A · {"XYZ"[before.axis]} = {(before.offset*1e9).toPrecision(5)} nm · {before.cells} cells
        {" · "}{before.generation}{before.generation !== generation && " (previous)"}</span>
      {after && <>
        <span>B · {after.cells} cells · {after.generation}</span>
        <label>Show <select value={cuts.mode} onChange={e => cuts.show(e.target.value as Mode)}>
          {["A","B","Overlay"].map(m => <option key={m}>{m}</option>)}
        </select></label>
      </>}
      <Button type="button" size="sm" onClick={cuts.clear}>Clear sections</Button>
    </>}
    {[before, after].map((cut,i) => cut?.probe && <div className="w-full" key={i}>
      <strong>{i ? "B" : "A"} · Probe</strong>
      {cut.probeError && <p role="alert">{cut.probeError}</p>}
      {cut.runs && <ol className="max-h-24 overflow-auto">
        {cut.runs.map((r,j) => <li key={j}>{r.marker === null ? "Outside" : r.marker === 0 ? "Air" : "Marker " + r.marker}
          {" · "}{(r.length*1e9).toPrecision(5)} nm · {r.cells} cells</li>)}
      </ol>}
    </div>)}
    {pending && <Button type="button" size="sm" onClick={cuts.cancel}>Cancel cut</Button>}
    {!cuts.available && <span>Build a volume mesh to cut a section.</span>}
    {cuts.error && <span role="alert">{cuts.error}</span>}
  </div>;
}

function Segments({ cut, color }: { cut: Cut; color: Viewport3DColors["accent"] }) {
  const probe = cut.probe && !cut.probeError ? Float32Array.from([...cut.probe.start, ...cut.probe.end]) : null;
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
