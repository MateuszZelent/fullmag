import { Raycaster, Vector2, Vector3, type Camera } from "three";
import type { CadCatalog, CadEntity, CadLevel } from "@/shared/domain/mesh/cadSelection";

const ignoreSelection = () => {};

/** Some R3F layers select on pointerdown, before CAD can consume the click. */
export function cadSceneOverrides(active: boolean) {
  return active ? {
    cadPickingActive: true,
    moveToolObjectId: null,
    onSelectObject: ignoreSelection,
    onSelectPart: ignoreSelection,
    onSelectRegion: ignoreSelection,
    onSelectDomain: ignoreSelection,
    onSelectPlanarMonitor: ignoreSelection,
    onSelectFdmTarget: ignoreSelection,
    onSelectFdmUniverseOutsideSupport: ignoreSelection,
    onSelectFdmCell: ignoreSelection,
  } : {};
}

export function bindCadPointer(
  canvas: HTMLCanvasElement,
  hit: (x: number, y: number) => CadEntity | null,
  hover: (entity: CadEntity | null) => void,
  pick: (entity: CadEntity, altKey: boolean) => void,
) {
  const abort = new AbortController();
  const options = { capture: true, signal: abort.signal };
  let start: { x: number; y: number; id: number } | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const cancel = () => {
    start = null;
    clearTimeout(timer);
    hover(null);
  };
  const moved = (event: MouseEvent) =>
    !start || Math.hypot(start.x - event.clientX, start.y - event.clientY) > 4;

  // OrbitControls must receive the entire pointer stream, including missed picks.
  canvas.addEventListener("pointerdown", event => {
    cancel();
    if (event.isPrimary && event.button === 0) {
      start = { x: event.clientX, y: event.clientY, id: event.pointerId };
    }
  }, options);
  canvas.addEventListener("pointermove", event => {
    if (start && (event.pointerId !== start.id || moved(event))) start = null;
    if (event.buttons || !event.isPrimary || event.pointerType === "touch") return;
    clearTimeout(timer);
    const { clientX, clientY } = event;
    timer = setTimeout(() => hover(hit(clientX, clientY)), 65);
  }, options);
  canvas.addEventListener("pointercancel", cancel, options);
  canvas.addEventListener("pointerleave", cancel, options);
  canvas.addEventListener("wheel", cancel, options);
  canvas.addEventListener("click", event => {
    event.stopImmediatePropagation();
    const select = !moved(event);
    start = null;
    if (!select) return;
    const entity = hit(event.clientX, event.clientY);
    if (entity) pick(entity, event.altKey);
  }, options);
  return () => {
    abort.abort();
    clearTimeout(timer);
  };
}

/** Keep triangle lists separate from polylines. Each edge starts a new strip. */
export function cadDrawPositions(source: Float64Array, entities: readonly CadEntity[]) {
  const count = entities.reduce((n, e) => n + (e.level === "edge" ? 2 * (e.count - 1) : e.count), 0);
  const buffer = new Float32Array(count * 3);
  let write = 0;
  for (const entity of entities) {
    const start = entity.offset * 3;
    const end = start + entity.count * 3;
    if (entity.level !== "edge") {
      buffer.set(source.subarray(start, end), write);
      write += end - start;
    } else {
      for (let i = start; i + 3 < end; i += 3) {
        for (let j = 0; j < 6; j++) buffer[write++] = source[i + j];
      }
    }
  }
  return buffer;
}

/** A CSS pixel tolerance keeps picking independent of zoom, SI scale and DPR.
 * Only run on selection or settled hover, never in the render loop. */
export function pickCatalogPoint(
  catalog: CadCatalog, level: CadLevel, camera: Camera,
  view: { width: number; height: number }, x: number, y: number,
): CadEntity | null {
  if (view.width <= 0 || view.height <= 0) return null;
  const ray = new Raycaster();
  ray.setFromCamera(new Vector2(2*x/view.width - 1, 1 - 2*y/view.height), camera);
  const a = new Vector3(), b = new Vector3(), c = new Vector3(), hit = new Vector3();
  let best: CadEntity | null = null;
  let distance = 9 ** 2, depth = Infinity;
  function candidate(row: CadEntity, d: number, z: number) {
    if (z < -1 || z > 1) return;
    if (best && row.id !== best.id && Math.abs(d - distance) < 1e-8 && Math.abs(z - depth) < 1e-12) {
      best = { ...best, ambiguous: true };
      return;
    }
    if (d < distance || (d === distance && z < depth)) {
      best = row;
      distance = d;
      depth = z;
    }
  }
  const screen = (v: Vector3, i: number) => {
    v.fromArray(catalog.positions, i * 3).project(camera);
    v.x = (v.x + 1) * view.width / 2;
    v.y = (1 - v.y) * view.height / 2;
  };
  for (const row of catalog.entities) {
    if (row.level !== level) continue;
    const end = row.offset + row.count;
    if (level === "vertex" || level === "edge") {
      screen(a, row.offset);
      if (level === "vertex") candidate(row, (x-a.x)**2 + (y-a.y)**2, a.z);
      for (let i = row.offset + 1; i < end; i++) {
        screen(b, i);
        const dx = b.x - a.x, dy = b.y - a.y;
        const t = Math.max(0, Math.min(1, ((x-a.x)*dx + (y-a.y)*dy) / (dx*dx + dy*dy || 1)));
        candidate(row, (x-a.x-t*dx)**2 + (y-a.y-t*dy)**2, a.z + t*(b.z-a.z));
        a.copy(b);
      }
    } else {
      for (let i = row.offset; i < end; i += 3) {
        a.fromArray(catalog.positions, i*3);
        b.fromArray(catalog.positions, i*3 + 3);
        c.fromArray(catalog.positions, i*3 + 6);
        if (ray.ray.intersectTriangle(a, b, c, false, hit)) candidate(row, 0, hit.project(camera).z);
      }
    }
  }
  return best;
}
