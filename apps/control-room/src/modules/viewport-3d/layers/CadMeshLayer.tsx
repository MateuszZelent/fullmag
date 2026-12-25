"use client";

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useThree } from "@react-three/fiber";
import { Color, DoubleSide, GreaterStencilFunc, Matrix4, ReplaceStencilOp, Vector3, type ColorRepresentation, type Group, type InstancedMesh } from "three";
import { LineMaterial } from "three/examples/jsm/lines/LineMaterial.js";
import { LineSegments2 } from "three/examples/jsm/lines/LineSegments2.js";
import { LineSegmentsGeometry } from "three/examples/jsm/lines/LineSegmentsGeometry.js";
import { observeCadPreview } from "@/kernel/events/cadPreview";
import type { CadPreview as Preview, KernelEventMap } from "@/kernel/events/eventTypes";
import type { ModuleProps } from "@/kernel/types";
import { cadLevels, type CadEntity, type CadLevel } from "@/shared/domain/mesh/cadSelection";
import { useBatchedInvalidate } from "../viewport3dBatchedInvalidate";
import type { Viewport3DColors } from "../viewport3dTypes";
import { bindCadPointer, cadDrawPositions, pickCatalogPoint } from "./cadMeshPicking";

type Bus = ModuleProps["kernel"]["bus"];

export function useCadMeshTool(bus: Bus, session: string | null) {
  const [tool, set] = useState<KernelEventMap["mesh:cad-preview"] | null>(null);
  useEffect(() => {
    if (session) return observeCadPreview(bus, session, set);
  }, [bus, session]);
  return tool && tool.session === session ? tool.preview : null;
}

function palette(colors: Viewport3DColors) {
  return { available: colors.accent, hovered: colors.textPrimary ?? colors.field, selected: colors.success ?? colors.field,
    excluded: colors.danger ?? colors.wire, reference: colors.textSecondary ?? colors.wire };
}

export function CadMeshToolbar({ tool, colors }: { tool: Preview; colors: Viewport3DColors }) {
  const swatches = useMemo(() => Object.entries(palette(colors)).map(([key, color]) =>
    [key, new Color(color).getStyle()] as const), [colors]);
  return <aside aria-label="CAD preview" data-slot="cad-preview" data-cad-revision={tool.catalog.revision}
    className="pointer-events-none absolute bottom-10 left-3 z-10 max-w-[90%] space-y-1 rounded-lg border border-fm-border bg-fm-panel p-2 text-xs shadow-sm">
    <strong>{cadLevels[tool.target.level]} · {tool.action === "add" ? "Add" : "Exclude"} · {tool.selected.size} selected</strong>
    <div className="flex flex-wrap gap-3">{swatches.map(([key, color]) =>
      <span key={key} className="inline-flex items-center gap-1 capitalize">
        <span aria-hidden className="inline-block h-1.5 w-4 rounded" style={{ backgroundColor: color }} />{key}
      </span>)}</div>
    <p>Click to pick · Alt-click to exclude · Drag to orbit</p>
    {tool.target.level !== "domain" && tool.selected.size > 0 &&
      <p>Zone before material and air clipping · {Number((tool.target.thickness * 1e9).toPrecision(4))} nm</p>}
  </aside>;
}

// Blend each projected zone once per sample, regardless of curve subdivision.
// The transition renders first. Only the core can then replace its stencil value.
function zoneStencil(order: number) {
  return {
    stencilWrite: true,
    stencilRef: order === 991 ? 1 : 2,
    stencilFunc: GreaterStencilFunc,
    stencilZPass: ReplaceStencilOp,
  } as const;
}

function CadLines({ positions, color, width, opacity, zone = false, order }: {
  positions: Float32Array; color: ColorRepresentation; width: number; opacity: number; zone?: boolean; order: number;
}) {
  const line = useMemo(() => {
    const geometry = new LineSegmentsGeometry().setPositions(positions);
    const material = new LineMaterial({ color: new Color(color).getHex(), linewidth: width, worldUnits: zone,
      depthWrite: false, depthTest: false, transparent: true, opacity, toneMapped: false });
    if (zone) Object.assign(material, zoneStencil(order));
    const object = new LineSegments2(geometry, material);
    object.renderOrder = order;
    object.userData.cadZone = zone;
    object.raycast = () => {};
    return object;
  }, [positions, color, width, zone, opacity, order]);
  useEffect(() => () => { line.geometry.dispose(); line.material.dispose(); }, [line]);
  return <primitive object={line} />;
}

const noPick = () => {};
function VertexZones({ positions, color, radius, opacity, order }: {
  positions: Float32Array; color: ColorRepresentation; radius: number; opacity: number; order: number;
}) {
  const ref = useRef<InstancedMesh>(null);
  useLayoutEffect(() => {
    const mesh = ref.current;
    if (!mesh) return;
    const matrix = new Matrix4().makeScale(radius, radius, radius);
    for (let i = 0; i < positions.length; i += 3) {
      mesh.setMatrixAt(i / 3, matrix.setPosition(positions[i], positions[i + 1], positions[i + 2]));
    }
    mesh.instanceMatrix.needsUpdate = true;
    mesh.computeBoundingSphere();
  }, [positions, radius]);
  return <instancedMesh raycast={noPick} ref={ref} args={[undefined, undefined, positions.length / 3]}
    renderOrder={order} userData={{ cadZone: true }}>
    <sphereGeometry args={[1, 12, 8]} />
    <meshBasicMaterial {...zoneStencil(order)} transparent color={color} opacity={opacity} depthWrite={false} depthTest={false} />
  </instancedMesh>;
}

/** Offset each sampled face along its own SI normal; no triangle edges are shown. */
function boundaryEnvelope(positions: Float32Array, distance: number) {
  const out = new Float32Array(2 * positions.length);
  const a = new Vector3(), b = new Vector3(), n = new Vector3();
  for (let i = 0; i < positions.length; i += 9) {
    a.fromArray(positions, i);
    b.fromArray(positions, i+3).sub(a);
    n.fromArray(positions, i+6).sub(a).cross(b).normalize().multiplyScalar(distance);
    for (let j = 0; j < 9; j++) {
      const offset = n.getComponent(j % 3);
      out[i+j] = positions[i+j] + offset;
      out[positions.length+i+j] = positions[i+j] - offset;
    }
  }
  return out;
}

function CadBatch({ positions, color, level, selected = false, hovered = false, radius = 0, opacity = 1, transition = false }: {
  positions: Float32Array; color: ColorRepresentation; level: CadLevel; selected?: boolean; hovered?: boolean; radius?: number; opacity?: number; transition?: boolean;
}) {
  const zone = radius > 0;
  const points = useMemo(() => level === "boundary" && zone ? boundaryEnvelope(positions, radius) : positions,
    [level, positions, zone, radius]);
  if (!points.length) return null;
  const order = zone ? (transition ? 991 : 992) : hovered ? 993 : selected ? 998 : 994;
  if (level === "edge") return <CadLines positions={points} color={color} width={zone ? 2 * radius : hovered ? 7 : selected ? 4 : 2}
    opacity={opacity} zone={zone} order={order} />;
  if (level === "vertex" && zone) return <VertexZones order={order} positions={points} color={color} radius={radius} opacity={opacity} />;
  const geometry = <bufferGeometry><bufferAttribute attach="attributes-position" args={[points, 3]} /></bufferGeometry>;
  if (level === "vertex") return <points renderOrder={order} raycast={noPick}>{geometry}
    <pointsMaterial color={color} size={hovered ? 15 : selected ? 11 : 7} sizeAttenuation={false} transparent
      opacity={opacity} depthTest={false} depthWrite={false} toneMapped={false} /></points>;
  return <mesh renderOrder={order} raycast={noPick} userData={{ cadZone: zone }}>{geometry}
    <meshBasicMaterial {...(zone ? zoneStencil(order) : {})} side={DoubleSide} color={color} transparent opacity={zone ? opacity : hovered ? .35 : selected ? .48 : .14}
      depthWrite={false} depthTest={false} toneMapped={false} /></mesh>;
}

export function CadMeshLayer({ tool, bus, colors }: { tool: Preview; bus: Bus; colors: Viewport3DColors }) {
  const { gl, camera } = useThree();
  const group = useRef<Group>(null);
  const invalidate = useBatchedInvalidate();
  const { target, selected, catalog, ramp } = tool;
  const level = target.level;
  const tint = palette(colors);
  const [hover, setHover] = useState<CadEntity | null>(null);
  const hovered = useMemo(() => hover?.level === level && catalog.entities.includes(hover) ? hover : null,
    [catalog, hover, level]);
  const highlight = useMemo(() => hovered ? cadDrawPositions(catalog.positions, [hovered]) : null,
    [catalog, hovered]);
  const batches = useMemo(() => {
    const included: CadEntity[] = [], available: CadEntity[] = [], excluded: CadEntity[] = [], reference: CadEntity[] = [];
    const negative = new Set(target.exclude);
    for (const entity of catalog.entities) {
      if (entity.level !== level) continue;
      if (entity.unavailable_reason) reference.push(entity);
      else if (selected.has(entity.id)) included.push(entity);
      else if (negative.has(entity.id)) excluded.push(entity);
      else available.push(entity);
    }
    return {
      selected: cadDrawPositions(catalog.positions, included),
      reference: cadDrawPositions(catalog.positions, reference),
      available: cadDrawPositions(catalog.positions, available),
      excluded: cadDrawPositions(catalog.positions, excluded),
    };
  }, [catalog, level, selected, target.exclude]);

  useLayoutEffect(() => { invalidate(); }, [tool, highlight, invalidate]);
  useEffect(() => {
    const canvas = gl.domElement;
    return bindCadPointer(canvas, (x, y) => {
      const rect = canvas.getBoundingClientRect();
      return pickCatalogPoint(catalog, level, camera, rect, x - rect.left, y - rect.top);
    }, setHover, (entity, altKey) => {
      bus.emit("mesh:cad-pick", {
        objectId: tool.objectId, ruleId: tool.ruleId, revision: catalog.revision, entityId: entity.id,
        action: altKey ? "exclude" : tool.action, ambiguous: entity.ambiguous,
      });
    });
  }, [bus, camera, catalog, gl, level, tool.action, tool.objectId, tool.ruleId]);

  useEffect(() => {
    if (process.env.NODE_ENV === "production" && process.env.NEXT_PUBLIC_AUDIT_BUILD !== "1") return;
    const audit = window as Window & { __FULLMAG_CONFIG__?: { enableAuditHooks?: unknown }; __FULLMAG_READ_VIEWPORT_3D_CAD__?: () => unknown };
    if (audit.__FULLMAG_CONFIG__?.enableAuditHooks !== true) return;
    const read = () => {
      const rect = gl.domElement.getBoundingClientRect();
      const points: { id: string; x: number; y: number }[] = [];
      const p = new Vector3(), q = new Vector3();
      let probes = 0, zones = 0;
      group.current?.traverse(obj => { if (obj.visible && obj.userData.cadZone) zones++; });
      for (const row of [...catalog.entities].sort((a, b) => Number(b.intersection) - Number(a.intersection))) {
        if (row.level !== level || row.ambiguous || row.seam || row.unavailable_reason) continue;
        if (points.length >= 12 || ++probes > 64) break;
        const i = 3 * (row.offset + Math.floor((row.count - 1) / 2));
        p.fromArray(catalog.positions, i);
        if (level === "edge") p.lerp(q.fromArray(catalog.positions, i + 3), .5);
        p.project(camera);
        const x = Math.round(rect.left + (1 + p.x) * rect.width / 2);
        const y = Math.round(rect.top + (1 - p.y) * rect.height / 2);
        if (document.elementFromPoint(x, y) !== gl.domElement) continue;
        if (points.some(other => Math.hypot(x - other.x, y - other.y) < 10)) continue;
        const candidate = pickCatalogPoint(catalog, level, camera, rect, x - rect.left, y - rect.top);
        if (candidate?.id === row.id && !candidate.ambiguous) {
          points.push({ id: row.id, x, y });
        }
      }
      return { level, mode: target.mode, revision: catalog.revision, hovered: hovered?.id ?? null,
        selected: [...selected], thickness: target.thickness, ramp, zones, points };
    };
    audit.__FULLMAG_READ_VIEWPORT_3D_CAD__ = read;
    return () => {
      if (audit.__FULLMAG_READ_VIEWPORT_3D_CAD__ === read) delete audit.__FULLMAG_READ_VIEWPORT_3D_CAD__;
    };
  }, [camera, catalog, gl, hovered, level, ramp, selected, target.mode, target.thickness]);

  return <group ref={group} name="CAD selection">
    {level !== "domain" && target.thickness > 0 && Number.isFinite(target.thickness) && <>
      {ramp != null && ramp > 0 && <CadBatch level={level} positions={batches.selected} color={tint.selected}
        transition radius={target.thickness + ramp} opacity={.09} />}
      <CadBatch level={level} positions={batches.selected} color={tint.selected} radius={target.thickness} opacity={.22} />
    </>}
    {highlight && <CadBatch level={level} positions={highlight} color={tint.hovered} hovered />}
    <CadBatch level={level} positions={batches.reference} color={tint.reference} opacity={.88} />
    <CadBatch level={level} positions={batches.available} color={tint.available} opacity={.84} />
    <CadBatch level={level} positions={batches.excluded} color={tint.excluded} />
    <CadBatch level={level} positions={batches.selected} color={tint.selected} selected />
  </group>;
}
