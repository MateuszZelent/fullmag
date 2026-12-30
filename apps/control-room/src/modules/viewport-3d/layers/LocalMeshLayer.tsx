"use client";

import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useThree } from "@react-three/fiber";
import { Color, type Group, InstancedMesh, Matrix4, Plane, Quaternion, Raycaster, Vector2, Vector3 } from "three";
import type { ModuleProps } from "@/kernel/types";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { readWoodpileParams, validateWoodpile, woodpileMetrics } from "@/shared/domain/geometry/woodpile";
import type { LocalMeshTarget, MeshVector } from "@/shared/domain/mesh/localRules";
import { Button } from "@/shared/ui/Button";
import { useBatchedInvalidate } from "../viewport3dBatchedInvalidate";
import type { Viewport3DPrimitiveRenderModel } from "../viewport3dPrimitiveModel";
import type { Viewport3DColors } from "../viewport3dTypes";
import type { Viewport3DTopologyRenderModel } from "../viewport3dRenderModel";
import { SectionControls, SectionLines, useMeshSections } from "./MeshSections";
import { crossingSize, targetAtPoint } from "./ruleAtPoint";
import {
  allowsCrossingExclusion, bindLocalMeshEvents, crossingMarkerEdit, localGeometry, selectedSurface,
} from "./localMeshPicking";
import { rimPreview, woodpileCrossings, woodpileRods, type WoodpileCrossing } from "./woodpilePreview";

type Bus = ModuleProps["kernel"]["bus"];
export function WeakMeshGroup({ bus, generation, colors }: {
  bus: Bus; generation?: string | null; colors: Viewport3DColors;
}) {
  const [weak, setWeak] = useState<KernelEventMap["mesh:local-weak-group"]>(null);
  useEffect(() => {
    const off = bus.on("mesh:local-weak-group", setWeak);
    return () => off();
  }, [bus]);
  if (!weak || !generation || weak.generationId !== generation) return null;
  return <mesh position={weak.center} renderOrder={1200} userData={{ meshRuleZone: true }}>
    <boxGeometry args={weak.size} />
    <meshBasicMaterial wireframe color={colors.danger ?? colors.accent} transparent
      depthWrite={false} depthTest={false} />
  </mesh>;
}

type Edit = Omit<KernelEventMap["mesh:local-rule-preview"], "session">;
type Tool = NonNullable<ReturnType<typeof useLocalMeshTool>>;

export function useLocalMeshTool(bus: Bus, model: Viewport3DPrimitiveRenderModel | null, session: string | null, topology: Viewport3DTopologyRenderModel | null | undefined, topologyCurrent: boolean) {
  const [event, setEvent] = useState<(Edit & { session: string | null }) | null>(null);
  const [pair, setPair] = useState(0);
  const [row, setRow] = useState(0);
  const [hover, setHover] = useState("");
  useEffect(() => {
    const off = bus.on("mesh:local-rule-preview", (e) => {
      if (e.session && e.session !== session) return;
      setEvent(e.editing || e.rule || e.shellZones !== undefined ? { ...e, session } : null);
      setHover("");
    });
    if (session) bus.emit("mesh:local-rule-preview-requested", { session });
    return () => off();
  }, [bus, session]);
  const object = event && session === event.session
    ? model?.objects.find(o => o.objectId === event.objectId) : null;
  const { geometry, matrix } = useMemo(() => localGeometry(object), [object]);
  const [picked, setPicked] = useState<{ owner: string; hit: string } | null>(null);
  const selectedId = picked?.owner === object?.objectId ? picked?.hit : undefined;
  const spec = useMemo(() => {
    if (String(geometry.geometry_kind ?? geometry.kind).toLowerCase() !== "woodpile") return null;
    const value = readWoodpileParams((geometry.geometry_params ?? geometry.params ?? geometry) as Record<string, unknown>);
    return validateWoodpile(value) ? null : value;
  }, [geometry]);
  const layer = Math.min(pair, Math.max((spec?.layers ?? 2) - 2, 0));
  const rowFilter = spec && spec.rods_per_layer > 64 ? Math.min(row, spec.rods_per_layer-1) : undefined;
  const hits = useMemo(() => spec ? woodpileCrossings(spec, layer, rowFilter) : [], [layer, rowFilter, spec]);
  const current = topologyCurrent && !!object && object.meshState !== "mesh-stale";
  const cuts = useMeshSections(topology, JSON.stringify([session, event?.objectId]), current);
  if (!object || !event) return null;
  return { object, cuts, matrix, spec, hits, selectedId, setPicked, rowFilter, setRow, layer, setPair, rule: event.rule, rules: event.rules, background: event.background, shellZones: event.shellZones, bus, hover, setHover };
}

function choose(
  tool: Pick<Tool, "bus" | "object" | "rule" | "setHover">, hit: WoodpileCrossing, action: "one" | "all" | "exclude",
) {
  const edit = crossingMarkerEdit(tool.rule, hit, action);
  if (!edit) {
    tool.setHover("Select an enabled Layer pairs rule for this crossing before using Alt-click.");
    return false;
  }
  tool.bus.emit("mesh:local-rule-edit", { objectId: tool.object.objectId, ...edit });
  return true;
}

function SelectionPanel({ tool, children }: { tool: Tool; children: ReactNode }) {
  const [collapsed, setCollapsed] = useState(false);
  const { cuts } = tool;
  let summary = "";
  if (cuts.before) {
    const currentA = cuts.available && cuts.before.generation === cuts.generation;
    summary = currentA ? "Section A" : "Section A (previous)";
    if (cuts.after && cuts.mode === "B") summary = cuts.available ? "Section B" : "Section B (previous)";
    if (cuts.after && cuts.mode === "Overlay") summary = "Sections A + B";
  }
  if (cuts.error) summary = "Check last measurement";
  if (cuts.pending) summary = "Measuring…";
  return (
    <aside aria-label={tool.shellZones !== undefined ? "Shell preview" : "Local mesh selection"}
      data-slot="mesh-3d-selection"
      className="absolute bottom-10 left-3 z-10 flex max-h-[75%] max-w-[min(31rem,90%)] flex-col rounded-lg border border-fm-border bg-fm-panel text-xs shadow-sm">
      <div className="flex shrink-0 items-center justify-between gap-2 px-2 py-1">
        <strong className="min-w-0 truncate" title={tool.object.label}>{tool.object.label}</strong>
        <Button size="sm" type="button" variant="ghost" aria-expanded={!collapsed}
          onClick={() => setCollapsed(c => !c)}>{collapsed ? "Show controls" : "Hide controls"}</Button>
      </div>
      {collapsed && summary && <p role="status" className="px-2 pb-1">{summary}</p>}
      <div hidden={collapsed} className="min-h-0 overflow-y-auto break-words px-2 pb-2">{children}</div>
    </aside>
  );
}

export function LocalMeshToolbar({ tool, children }: { tool: Tool; children?: ReactNode }) {
  const { layer, hits, object, spec, rule } = tool;
  const { selectedId, setPicked } = tool;
  const hit = hits.find(h => h.id === selectedId) ?? hits.find(h => h.id === rule?.target.hit_id) ?? hits[0];
  const canExclude = hit && allowsCrossingExclusion(rule, hit);
  const anchor = rule?.target.center ?? hit?.center;
  const objectFrame = !rule?.target.center || rule.frame === "object";
  const center = useMemo(() => {
    if (!anchor) return object.bounds.center;
    return objectFrame ? new Vector3(...anchor).applyMatrix4(tool.matrix).toArray() : anchor;
  }, [anchor, object.bounds.center, objectFrame, tool.matrix]);
  const count = hits.filter(h => crossingSize(h, rule) !== null).length;
  if (tool.shellZones !== undefined) return <SelectionPanel tool={tool}>
    {tool.shellZones && <p>{tool.shellZones.label} · {tool.shellZones.boxes.length ? "Selection envelope" : "Outside stack"}</p>}
    <SectionControls cuts={tool.cuts} center={object.bounds.center} />
  </SelectionPanel>;
  return (
    <SelectionPanel tool={tool}>
      <div className="flex flex-wrap items-center gap-2">
        {spec && hit ? <>
          <label>Layers <select value={layer} onChange={e => tool.setPair(Number(e.target.value))}>
            {Array.from({ length: spec.layers - 1 }, (_, i) =>
              <option value={i} key={i}>{i} / {i + 1}</option>)}
          </select></label>
          {tool.rowFilter != null && <label>Preview row <select value={tool.rowFilter}
            onChange={e => tool.setRow(Number(e.target.value))}>
            {Array.from({ length: spec.rods_per_layer }, (_, i) =>
              <option value={i} key={i}>R{i}</option>)}
          </select></label>}
          <label>Crossing <select value={hit.id} onChange={e => setPicked({ owner: object.objectId, hit: e.target.value })}>
            {hits.map(h => <option value={h.id} key={h.id}>{h.id}</option>)}
          </select></label>
          <Button type="button" size="sm" onClick={() => choose(tool, hit, "one")}>Refine one</Button>
          <Button type="button" size="sm" onClick={() => choose(tool, hit, "all")}>Refine layer pair</Button>
          {rule && canExclude &&
            <Button type="button" size="sm" onClick={() => choose(tool, hit, "exclude")}>
              {rule.exclude?.includes(hit.id) ? "Include" : "Exclude"}
            </Button>}
        </> : null}
      </div>
      {spec && <p>{count} / {hits.length} selected here · {woodpileMetrics(spec).crossings} total.
        {tool.rowFilter != null && " The preview shows one row. Layer rules apply to the entire pair."}
        {spec.shell_thickness > 0 && " Outer envelope preview. Inspect the built shell in section."}</p>}
      <p role="status">{tool.hover || (hits.length ?
        "Click a marker. Shift-click selects a layer pair." + (canExclude ? " Alt-click toggles exceptions." : "") :
        "Shift-click the edited surface to place a point. Add Alt for the far side. Drag the center to move. Ctrl-hover to inspect size.")}</p>
      {children}
      <SectionControls cuts={tool.cuts} center={center} />
    </SelectionPanel>
  );
}

/** One draw call for every marker on the selected layer pair, including occluded hits. */
function Markers({ tool, colors }: { tool: Tool; colors: Viewport3DColors }) {
  const mesh = useRef<InstancedMesh>(null);
  const invalidate = useBatchedInvalidate();
  const { hits, spec, matrix, rule } = tool;
  useLayoutEffect(() => {
    if (!mesh.current || !spec) return;
    const marker = new Matrix4();
    const color = new Color();
    hits.forEach((hit, i) => {
      const active = crossingSize(hit, rule);
      const radius = Math.min(spec.pitch * .15, spec.radius * .42) * (active ? 1 : .65);
      marker.makeScale(radius, radius, radius).setPosition(...hit.center).premultiply(matrix);
      mesh.current!.setMatrixAt(i, marker);
      mesh.current!.setColorAt(i, color.set(active ? colors.success ?? colors.field : colors.accent));
    });
    mesh.current.instanceMatrix.needsUpdate = true;
    if (mesh.current.instanceColor) mesh.current.instanceColor.needsUpdate = true;
    mesh.current.computeBoundingSphere();
    invalidate();
  }, [colors, hits, invalidate, matrix, rule, spec]);
  return <instancedMesh ref={mesh} args={[undefined, undefined, hits.length]} renderOrder={999}
    userData={{ meshRuleMarker: true }}>
    <sphereGeometry args={[1, 12, 8]} />
    <meshBasicMaterial transparent opacity={0.88} depthTest={false} depthWrite={false} />
  </instancedMesh>;
}

function ProceduralZones({ tool, color, extra }: { tool: Tool; color: Viewport3DColors["accent"]; extra: number }) {
  const mesh = useRef<InstancedMesh>(null);
  const invalidate = useBatchedInvalidate();
  const { spec, hits, matrix, rule } = tool;
  const target = rule?.target;
  const centers = useMemo(() => {
    if (!rule || !spec || !target) return [];
    if (target.kind !== "caps") return hits.filter(h => crossingSize(h,rule) != null).map(h => h.center);
    return woodpileRods(spec).filter(r => target.layer == null || r.layer === target.layer)
      .flatMap(rod => [-1,1].map(sign => {
        const c: MeshVector = [...rod.center];
        c[rod.layer % 2] += sign*(spec.length/2-spec.radius);
        return c;
      }));
  }, [hits, rule, spec, target]);
  const radius = target?.radius ?? (target?.kind === "caps" && spec ? Math.max(spec.radius,spec.half_height)
    : (hits[0]?.width ?? 0)/2 || (spec?.radius ?? 0)/2);
  const rim = useMemo(() => target?.zone === "rim"
    ? rimPreview(radius,(target.thickness ?? radius/4)+extra) : null, [extra, radius, target]);
  useLayoutEffect(() => {
    if (!mesh.current) return;
    const instance = new Matrix4();
    centers.forEach((c,i) => mesh.current!.setMatrixAt(i,instance.makeTranslation(...c).premultiply(matrix)));
    mesh.current.instanceMatrix.needsUpdate = true;
    mesh.current.computeBoundingSphere();
    invalidate();
  }, [centers, matrix, invalidate, radius, extra, rim]);
  if (!centers.length) return null;
  return <instancedMesh ref={mesh} args={[undefined,undefined,centers.length]} renderOrder={997}
    userData={{ meshRuleZone: true }}>
    {rim ? <bufferGeometry>
      <bufferAttribute attach="attributes-position" args={[rim.points,3]} />
      <bufferAttribute attach="index" args={[rim.index,1]} />
    </bufferGeometry> : <sphereGeometry args={[radius+extra,12,8]} />}
    <meshBasicMaterial wireframe color={color} transparent opacity={extra ? .23 : .54} depthWrite={false} depthTest={false} />
  </instancedMesh>;
}

function zonePose(target: LocalMeshTarget, h: number) {
  if (!target.center) return null;
  let center = target.center;
  let rotation: Quaternion | undefined;
  let height = target.height ?? target.thickness ?? h;
  if (target.axis || target.end) {
    const dir = target.end ? new Vector3(...target.end).sub(new Vector3(...center)) : new Vector3(...target.axis!);
    if (target.end) {
      height = dir.length();
      center = new Vector3(...center).addScaledVector(dir, 0.5).toArray();
    }
    rotation = new Quaternion().setFromUnitVectors(new Vector3(0, 1, 0), dir.normalize());
  }
  return { center, rotation, height };
}

function Zone({ target, h, extra, color }: {
  target: LocalMeshTarget; h: number; extra: number; color: Viewport3DColors["accent"];
}) {
  const pose = useMemo(() => zonePose(target, h), [target, h]);
  if (!pose) return null;
  const { center, rotation, height } = pose;
  const radius = (target.radius ?? h) + extra;
  return <mesh position={center} quaternion={rotation} renderOrder={997} userData={{ meshRuleZone: true }}>
    {target.kind === "box" && target.size ?
      <boxGeometry args={target.size.map(x => x + 2 * extra) as MeshVector} /> :
      rotation ? <cylinderGeometry args={[radius, radius, height + 2 * extra, 24]} /> :
      <sphereGeometry args={[radius, 16, 10]} />}
    <meshBasicMaterial color={color} wireframe transparent opacity={extra ? .23 : .54} depthWrite={false} depthTest={false} />
  </mesh>;
}

export function LocalMeshLayer({ tool, colors }: { tool: Tool; colors: Viewport3DColors }) {
  // Ordered edge splits use world-space midpoint tests, with no draggable rule handles.
  if (tool.shellZones !== undefined) return <>
    <SectionLines cuts={tool.cuts} colors={colors} />
    {tool.shellZones?.boxes.map(({ center, size }) => (
    <mesh key={center.join(",")} position={center} renderOrder={1000} userData={{ meshRuleZone: true }}>
      <boxGeometry args={size} />
      <meshBasicMaterial wireframe color={colors.accent} transparent opacity={0.75} depthWrite={false} depthTest={false} />
    </mesh>
  ))}</>;
  return <EditableLocalMeshLayer tool={tool} colors={colors} />;
}

function EditableLocalMeshLayer({ tool, colors }: { tool: Tool; colors: Viewport3DColors }) {
  const { gl, camera, scene } = useThree();
  const invalidate = useBatchedInvalidate();
  const { spec, hits, matrix, rule, rules, background, bus, object, setHover, setPicked } = tool;
  const target = rule?.target;
  const world = rule?.frame === "world";
  const zoneMatrix = useMemo(() => world ? new Matrix4() : matrix, [matrix, world]);
  const objectId = object.objectId;
  const drag = useRef<Group>(null);
  useEffect(() => {
    if (process.env.NODE_ENV === "production" && process.env.NEXT_PUBLIC_AUDIT_BUILD !== "1") return;
    const audit = window as Window & {
      __FULLMAG_CONFIG__?: { enableAuditHooks?: unknown };
      __FULLMAG_READ_VIEWPORT_3D_CROSSING__?: (id: string) => unknown;
    };
    if (audit.__FULLMAG_CONFIG__?.enableAuditHooks !== true) return;
    // Read the live projection only. Pointer events still use normal hit testing.
    const read = (id: string) => {
      const hit = hits.find(row => row.id === id);
      if (!hit) return null;
      const p = new Vector3(...hit.center).applyMatrix4(matrix).project(camera);
      const rect = gl.domElement.getBoundingClientRect();
      const x = Math.round(rect.left + (1 + p.x) * rect.width / 2);
      const y = Math.round(rect.top + (1 - p.y) * rect.height / 2);
      const target = document.elementFromPoint(x, y);
      return { x, y, depth: p.z, visible: Math.abs(p.z) <= 1 && target === gl.domElement,
        cover: target?.closest("[data-slot]")?.getAttribute("data-slot") ?? target?.tagName };
    };
    audit.__FULLMAG_READ_VIEWPORT_3D_CROSSING__ = read;
    return () => {
      if (audit.__FULLMAG_READ_VIEWPORT_3D_CROSSING__ === read) delete audit.__FULLMAG_READ_VIEWPORT_3D_CROSSING__;
    };
  }, [camera, gl, hits, matrix]);
  useEffect(() => {
    const canvas = gl.domElement;
    const project = new Vector3();
    const raycaster = new Raycaster();
    const plane = new Plane();
    const point = new Vector3();
    let pointer: number | null = null;
    const local = (p: Vector3) => world ? p : p.applyMatrix4(matrix.clone().invert());
    function ray(event: PointerEvent) {
      const rect = canvas.getBoundingClientRect();
      raycaster.setFromCamera(new Vector2(
        2 * (event.clientX - rect.left) / rect.width - 1,
        1 - 2 * (event.clientY - rect.top) / rect.height,
      ), camera);
      return rect;
    }
    function nearest(event: PointerEvent) {
      const rect = ray(event);
      let result: WoodpileCrossing | undefined;
      let best = 15;
      for (const hit of hits) {
        project.set(...hit.center).applyMatrix4(matrix).project(camera);
        if (Math.abs(project.z) > 1) continue;
        const d = Math.hypot((project.x + 1) * rect.width / 2 + rect.left - event.clientX,
          (1 - project.y) * rect.height / 2 + rect.top - event.clientY);
        if (d < best) { result = hit; best = d; }
      }
      return result;
    }
    function down(e: PointerEvent) {
      if (e.button || !e.isPrimary || pointer != null) return;
      const hit = nearest(e);
      if (hit && !e.ctrlKey) {
        e.stopImmediatePropagation();
        if (choose({ bus, object, rule, setHover }, hit, e.altKey ? "exclude" : e.shiftKey ? "all" : "one")) {
          setPicked({ owner: objectId, hit: hit.id });
        }
        return;
      }
      if (target?.center && rule?.enabled && !e.shiftKey) {
        const c = new Vector3(...target.center);
        if (!world) c.applyMatrix4(matrix);
        const mouse = raycaster.ray;
        if (mouse.distanceToPoint(c) <= Math.max(rule.hmax, object.bounds.radius * .025)) {
          plane.setFromNormalAndCoplanarPoint(camera.getWorldDirection(new Vector3()), c);
          e.stopImmediatePropagation();
          pointer = e.pointerId;
          canvas.setPointerCapture(pointer);
          return;
        }
      }
      if (!e.shiftKey) return;
      const picked = selectedSurface(raycaster.intersectObjects(scene.children, true), objectId,
        e.altKey, object.meshState === "mesh-stale");
      if (!picked) return;
      e.stopImmediatePropagation();
      bus.emit("mesh:local-rule-edit", { objectId,
        target: { kind: "point", center: picked.point.toArray() }, patch: { frame: "world" } });
    }
    function move(e: PointerEvent) {
      if (pointer === e.pointerId) {
        e.stopImmediatePropagation();
        ray(e);
        if (drag.current && raycaster.ray.intersectPlane(plane, point) && target?.center) {
          drag.current.position.copy(local(point)).sub(new Vector3(...target.center));
          invalidate();
        }
        return;
      }
      const hit = nearest(e);
      const picked = !hit && e.ctrlKey ? selectedSurface(raycaster.intersectObjects(scene.children, true),
        objectId, e.altKey, object.meshState === "mesh-stale") : null;
      if (!hit && !picked) { setHover(""); return; }
      const cursor = hit ? new Vector3(...hit.center).applyMatrix4(matrix) : picked!.point;
      const coords = cursor.clone().applyMatrix4(matrix.clone().invert());
      const { values, unresolved } = targetAtPoint(rules ?? [], background ?? null,
        cursor.toArray(), coords.toArray(), hits, (spec?.radius ?? 0)/2);
      const contributions = values.map(v => v.name + " " + (v.size * 1e9).toPrecision(4) + " nm");
      const source = hit ? hit.id + " · " + hit.state : "Surface";
      setHover(source + " · Local upper bounds · " + (contributions.join(" ≤ ") || "No explicit target") +
        (unresolved.length ? " · Requires build: " + unresolved.join(", ") : ""));
    }
    function finish(e?: PointerEvent) {
      if (pointer == null || (e && pointer !== e.pointerId)) return;
      const id = pointer;
      pointer = null;
      if (canvas.hasPointerCapture(id)) canvas.releasePointerCapture(id);
      if (drag.current) {
        const delta = drag.current.position.clone();
        drag.current.position.set(0, 0, 0);
        invalidate();
        if (e?.type === "pointerup" && rule && target?.center && delta.lengthSq() > 0) {
          const shift = (p: MeshVector) => new Vector3(...p).add(delta).toArray();
          bus.emit("mesh:local-rule-edit", { objectId, ruleId: rule.id, target: {
            ...target, center: shift(target.center), ...(target.end ? { end: shift(target.end) } : {}),
          } });
        }
      }
    }
    return bindLocalMeshEvents(canvas, window, down, move, finish);
  }, [background, bus, camera, gl, hits, invalidate, matrix, object, objectId, rule, rules, scene, setHover, setPicked, spec, target, world]);
  return <>
    <SectionLines cuts={tool.cuts} colors={colors} />
    {spec && hits.length > 0 && <Markers key={hits.length} tool={tool} colors={colors} />}
    {rule?.enabled && target?.center && <group matrix={zoneMatrix} matrixAutoUpdate={false}>
      <group ref={drag}>
        <Zone target={target} h={rule.hmax} extra={0} color={colors.accent} />
        {rule.transition > 0 && <Zone target={target} h={rule.hmax} extra={rule.transition} color={colors.field} />}
        <mesh position={target.center} renderOrder={1000} userData={{ meshRuleZone: true }}>
          <sphereGeometry args={[Math.max(rule.hmax, object.bounds.radius * .025), 12, 8]} />
          <meshBasicMaterial color={colors.accent} transparent depthWrite={false} depthTest={false} />
        </mesh>
      </group>
    </group>}
    {rule?.enabled && spec && ["caps","layers","crossing"].includes(rule.target.kind) && <>
      <ProceduralZones tool={tool} color={colors.accent} extra={0} />
      {rule.transition > 0 && <ProceduralZones tool={tool} color={colors.field} extra={rule.transition} />}
    </>}
  </>;
}
