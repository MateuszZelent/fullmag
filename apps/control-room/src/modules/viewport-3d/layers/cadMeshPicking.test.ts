import { describe, expect, it, vi } from "vitest";
import { OrthographicCamera, PerspectiveCamera, Vector3 } from "three";
import type { CadCatalog, CadEntity } from "@/shared/domain/mesh/cadSelection";
import { bindCadPointer, cadDrawPositions, cadSceneOverrides, pickCatalogPoint } from "./cadMeshPicking";

const edge: CadEntity = { id:"edge-a", object_ids:["a"], level:"edge", count:3, offset:0,
  intersection:false, material:false, seam:false, ambiguous:false, angle_deg:90 };
const catalog: CadCatalog = { revision: 1, entities:[
  edge, { ...edge, id:"edge-b", offset:3, count:2, object_ids:["b"] },
  { ...edge, id:"surface", level:"boundary", offset:5 },
  { ...edge, id:"point", level:"vertex", offset:5, count:1 },
], positions:new Float64Array([
  -1,0,0, 0,0,0, 0,1,0,  -1,-1,0, 1,-1,0,  1,1,0, 1,-1,0, -1,1,0,
]) };
const view = {width:400, height:400};

describe("CAD-only rendering and picking", () => {
  it("keeps the Inspector owner during direct R3F picks and restores scene picking on exit", () => {
    const select = vi.fn();
    const orbit = vi.fn();
    const scene = { onSelectObject: select, onSelectPart: select, onSelectDomain: select,
      onSelectRegion: select, onSelectPlanarMonitor: select, moveToolObjectId: "body",
      onCameraInteractionStart: orbit };
    const editing = { ...scene, ...cadSceneOverrides(true) };
    editing.onSelectObject();
    editing.onSelectPart();
    editing.onSelectDomain();
    editing.onSelectRegion();
    editing.onSelectPlanarMonitor();
    editing.onCameraInteractionStart();
    expect(orbit).toHaveBeenCalledOnce();
    expect(select).not.toHaveBeenCalled();
    expect(editing.moveToolObjectId).toBeNull();
    expect(editing.cadPickingActive).toBe(true);
    const restored = { ...scene, ...cadSceneOverrides(false) };
    restored.onSelectObject();
    expect(select).toHaveBeenCalledOnce();
    expect(restored.moveToolObjectId).toBe("body");
  });

  it("separates hover, selection and orbit, including a drag back to the origin and unmount", () => {
    vi.useFakeTimers();
    try {
      const canvas = new EventTarget() as HTMLCanvasElement;
      const orbit = vi.fn(), hover = vi.fn(), pick = vi.fn();
      const send = (type: string, x: number, buttons = 0, altKey = false) => canvas.dispatchEvent(
        Object.assign(new Event(type), { clientX: x, clientY: 10, button: 0, buttons, isPrimary: true, pointerId: 1, altKey }),
      );
      const release = bindCadPointer(canvas, x => x === 20 ? edge : null, hover, pick);
      const sceneClick = vi.fn();
      canvas.addEventListener("click", sceneClick);
      canvas.addEventListener("pointerdown", orbit);
      send("pointermove", 20);
      vi.runAllTimers();
      expect(hover).toHaveBeenLastCalledWith(edge);
      expect(pick).not.toHaveBeenCalled();
      send("pointerdown", 20, 1);
      send("pointermove", 80, 1);
      send("pointermove", 20, 1);
      send("click", 20);
      expect(orbit).toHaveBeenCalledOnce();
      expect(pick).not.toHaveBeenCalled();
      expect(hover).toHaveBeenLastCalledWith(null);
      send("pointerdown", 50, 1);
      send("click", 50);
      expect(sceneClick).not.toHaveBeenCalled();
      expect(pick).not.toHaveBeenCalled();
      send("pointerdown", 20, 1);
      send("click", 20, 0, true);
      expect(pick).toHaveBeenCalledOnce();
      expect(pick).toHaveBeenCalledWith(edge, true);
      send("pointermove", 20);
      release();
      vi.runAllTimers();
      send("pointerdown", 20, 1);
      send("click", 20);
      expect(pick).toHaveBeenCalledOnce();
      expect(sceneClick).toHaveBeenCalledOnce();
      expect(hover).toHaveBeenLastCalledWith(null);
    } finally {
      vi.useRealTimers();
    }
  });
  it("uses only successive samples, without a line between different edges or triangle diagonals", () => {
    expect([...cadDrawPositions(catalog.positions, catalog.entities.slice(0,2))]).toEqual([
      -1,0,0, 0,0,0, 0,0,0, 0,1,0, -1,-1,0, 1,-1,0,
    ]);
  });
  it("reports an unresolved hit when coincident catalog entities share the same screen position and depth", () => {
    const camera = new OrthographicCamera(-2,2,2,-2,.01,100);
    camera.position.set(0,0,5);
    camera.updateMatrixWorld();
    const overlap = { ...catalog, entities: [edge, { ...edge, id: "another" }] };
    expect(pickCatalogPoint(overlap, "edge", camera, view, 150, 200)?.ambiguous).toBe(true);
  });
  for (const camera of [new OrthographicCamera(-2,2,2,-2,.01,100), new PerspectiveCamera(50,1,.01,100)]) {
    it("resolves all owners and levels with " + camera.type, () => {
      camera.position.set(0,0,5);
      camera.updateMatrixWorld();
      const at = (x:number,y:number,level:CadEntity["level"]) => {
        const pos = new Vector3(x,y,0).project(camera);
        return pickCatalogPoint(catalog, level, camera, view, (pos.x+1)*200, (1-pos.y)*200)?.id;
      };
      expect(at(-.5,0,"edge")).toBe("edge-a");
      expect(at(.5,-1,"edge")).toBe("edge-b");
      expect(at(.5,.4,"edge")).toBeUndefined();
      expect(at(.5,.4,"boundary")).toBe("surface");
      expect(at(1,1,"vertex")).toBe("point");
      expect(at(1,1,"domain")).toBeUndefined();
    });
  }
});
