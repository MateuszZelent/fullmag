import { describe, expect, it } from "vitest";
import { cadSelection, defaultCadTarget, pickCadEntity, validateCadTarget, type CadEntity, type CadTarget } from "./cadSelection";
import { editLocalMeshRule, validateLocalMeshFields } from "./localRules";

const edge: CadEntity = { id: "e1", object_ids: ["a"], level: "edge", angle_deg: 40, seam: false,
  material: false, intersection: false, ambiguous: false, offset: 0, count: 2 };
const entities: CadEntity[] = [
  edge, { ...edge, id: "e2", angle_deg: 90, object_ids: ["b", "c"], material: true, intersection: true },
  { ...edge, id: "seam", seam: true }, { ...edge, id: "v", level: "vertex", count: 1 },
  { ...edge, id: "b", level: "boundary", count: 3 }, { ...edge, id: "d", level: "domain", count: 3 },
];
const target = defaultCadTarget(2e-9);
const select = (patch: Partial<CadTarget>, owner = "a") => cadSelection(entities, { ...target, ...patch }, owner);

describe("geometry selection, independent of display and FEM topology", () => {
  it("starts highlighted and unselected, then resolves owner, sharp, union and material filters", () => {
    expect(select({}).selected.size).toBe(0);
    expect(select({}).error).toMatch(/select/i);
    expect([...select({ mode: "all" }).selected]).toEqual(["e1", "e2"]);
    expect([...select({ mode: "object" }, "c").selected]).toEqual(["e2"]);
    for (const mode of ["sharp", "intersection", "material"] as const) {
      expect([...select({ mode, angle_deg: 90 }).selected]).toEqual(["e2"]);
    }
    for (const level of ["vertex", "boundary", "domain"] as const) {
      expect(select({ mode: "all", level }).selected.size).toBe(1);
    }
  });
  it("draws reference solids without counting them in any automatic selection", () => {
    const reference = { ...edge, id: "reference", unavailable_reason: "Reference only" };
    const catalog = [edge, reference];
    const automatic = cadSelection(catalog, { ...target, mode: "all" }, "a");
    expect(automatic.available).toHaveLength(2);
    expect([...automatic.selected]).toEqual(["e1"]);
    expect(cadSelection(catalog, { ...target, include: ["reference"] }, "a").error).toMatch(/Reference only/);
    expect(cadSelection([reference], { ...target, mode: "all" }, "a").error).toMatch(/Reference only/);
  });
  it("applies explicit additions and exclusions by stable ID across catalog reorderings", () => {
    const object = { ...target, mode: "object" as const };
    const plus = pickCadEntity(object, "e2", "add");
    const minus = pickCadEntity(plus, "e1", "exclude");
    expect([...cadSelection([...entities].reverse(), minus, "a").selected]).toEqual(["e2"]);
    expect(pickCadEntity(minus, "e1", "add").exclude).toEqual([]);
    expect(pickCadEntity(minus, "e2", "exclude").include).toEqual([]);
  });
  it("fails closed after a topology change or on ambiguity, including excluded IDs", () => {
    expect(select({ include: ["v"] }).error).toMatch(/missing|unavailable/i);
    expect(select({ mode: "all", exclude: ["gone"] }).error).toMatch(/gone/);
    expect(cadSelection([{ ...edge, ambiguous: true }], { ...target, mode: "all" }, "a").error).toMatch(/ambiguous/i);
  });
  it("allows an empty manual draft only while disabled, without skipping size validation", () => {
    const { fields, activeId } = editLocalMeshRule([], { target, patch: { enabled: false } }, 2e-9);
    expect(validateLocalMeshFields(fields)).toBeNull();
    expect(cadSelection(entities, target, "a", false).error).toBeNull();
    expect(cadSelection(entities, { ...target, include: ["gone"] }, "a", false).error).toMatch(/missing/i);
    expect(validateLocalMeshFields(editLocalMeshRule(fields, {}).fields)).toBeNull();
    const enabled = editLocalMeshRule(fields, { ruleId: activeId!, patch: { enabled: true } });
    expect(validateLocalMeshFields(enabled.fields)).toMatch(/select at least one CAD entity/i);
    const invalid = editLocalMeshRule(fields, { ruleId: activeId!, target: { ...target, growth: 1 } });
    expect(validateLocalMeshFields(invalid.fields)).toMatch(/growth/i);
  });
  it("preserves CAD settings in LocalRule and blocks invalid values before saving", () => {
    const valid = { ...target, include: ["e1"] };
    expect(validateCadTarget({ ...valid, axis: [1, 0, 0] } as CadTarget, 2e-9)).toBeTruthy();
    const { fields } = editLocalMeshRule([], { target: valid }, 2e-9);
    expect(validateLocalMeshFields(fields)).toBeNull();
    for (const patch of [{ hmin: 3e-9 }, { growth: 1 }, { angle_deg: 181 }, { thickness: 0 },
      { include: [] }, { exclude: ["e1"] }, { level: "domain", scope: "air" }, { mode: "sharp", level: "vertex" }]) {
      expect(validateCadTarget({ ...valid, ...patch } as CadTarget, 2e-9)).toBeTruthy();
    }
  });
});
