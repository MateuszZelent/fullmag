import { Group, Mesh, Vector3 } from "three";
import { describe, expect, it } from "vitest";
import type { Viewport3DPrimitiveObject } from "../viewport3dPrimitiveModel";
import { bindLocalMeshEvents, localGeometry, selectedSurface } from "./localMeshPicking";

describe("Local mesh editing in an overlapping scene", () => {
  it("releases pointer and Escape handlers when tools are switched or unmounted", () => {
    const canvas = new EventTarget() as HTMLCanvasElement;
    const keys = new EventTarget() as Window;
    const events: string[] = [];
    const key = () => Object.assign(new Event("keydown"), { key: "Escape" });
    const attach = () => bindLocalMeshEvents(canvas, keys, () => events.push("down"),
      () => events.push("move"), event => events.push(event?.type ?? "cancel"));
    const stop = attach();
    canvas.dispatchEvent(new Event("pointerdown"));
    keys.dispatchEvent(key());
    stop();
    keys.dispatchEvent(key());
    canvas.dispatchEvent(new Event("pointermove"));
    expect(events).toEqual(["down", "cancel", "cancel"]);
    const stopAgain = attach();
    keys.dispatchEvent(key());
    canvas.dispatchEvent(new Event("pointerup"));
    stopAgain();
    expect(events.slice(3)).toEqual(["cancel", "pointerup", "cancel"]);
  });

  it("uses the same translated and rotated pose for the preview and rule markers", () => {
    const primitive = {
      kind: "composite", translation: [30e-9, -5e-9, 0],
      rawGeometry: { geometry_kind: "Woodpile" },
    } as Viewport3DPrimitiveObject;
    const mark = new Vector3(10e-9, 0, 0);
    expect(mark.clone().applyMatrix4(localGeometry(primitive).matrix).x * 1e9).toBeCloseTo(40);
    const rotated = localGeometry({ ...primitive, transform: {
      translation: [30e-9, -5e-9, 0], rotation: [0, 0, Math.PI / 2],
    } });
    const center = mark.applyMatrix4(rotated.matrix).multiplyScalar(1e9);
    expect(center.x).toBeCloseTo(30);
    expect(center.y).toBeCloseTo(5);
  });

  it("selects only the front or back hit on the edited object, skipping hidden ancestors", () => {
    const surface = (id: string, shown = true) => {
      const group = new Group();
      group.visible = shown;
      group.userData.meshRuleSurfaceOwner = id;
      const object = new Mesh();
      object.userData.viewportMeshPartSurface = true;
      group.add(object);
      return { object };
    };
    const air = { object: new Mesh() };
    air.object.userData.viewportAirboxMeshPartSurface = true;
    const gizmo = { object: new Mesh() };
    gizmo.object.userData = { objectId: "a", gizmo: "transform" };
    const preview = { object: new Mesh() };
    preview.object.userData.meshRuleSurfaceOwner = "a";
    const first = surface("a"), last = surface("a");
    const hits = [air, surface("b"), gizmo, surface("a",false), first, last, surface("b")];
    expect(selectedSurface(hits, "a", false)).toBe(first);
    expect(selectedSurface(hits, "a", true)).toBe(last);
    expect(selectedSurface(hits, "c", false)).toBeUndefined();
    expect(selectedSurface([preview], "a", false)).toBe(preview);
    expect(selectedSurface(hits, "a", false, true)).toBeUndefined();
  });
});
