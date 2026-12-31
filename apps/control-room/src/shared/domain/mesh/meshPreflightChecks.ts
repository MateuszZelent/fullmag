import { computeSceneGeometryBoundsMeters } from "@/shared/domain/geometry/sceneGeometryBounds";

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function asVec3(value: unknown): [number, number, number] | null {
  if (!Array.isArray(value) || value.length < 3) return null;
  const x = value[0];
  const y = value[1];
  const z = value[2];
  if (
    typeof x === "number" &&
    Number.isFinite(x) &&
    typeof y === "number" &&
    Number.isFinite(y) &&
    typeof z === "number" &&
    Number.isFinite(z)
  ) {
    return [x, y, z];
  }
  return null;
}

function formatNmCompact(meters: number): string {
  const nm = meters * 1e9;
  return String(Number(nm.toPrecision(4)));
}

function hasFinitePositiveVector(
  value: unknown,
  requireAllPositive: boolean,
): boolean {
  if (!Array.isArray(value) || value.length < 3) return false;
  const values = value.slice(0, 3);
  if (
    !values.every(
      (component) => typeof component === "number" && Number.isFinite(component),
    )
  ) {
    return false;
  }
  return requireAllPositive
    ? values.every((component) => (component as number) > 0)
    : values.some((component) => (component as number) > 0);
}

export interface SceneAutomaticMeshSummary {
  active: boolean;
  airbox: boolean;
  bodyObjectIds: ReadonlySet<string>;
}

export function extractSceneAutomaticMesh(scene: unknown): SceneAutomaticMeshSummary {
  const automaticMesh = asRecord(asRecord(asRecord(scene)?.study)?.automatic_mesh);
  const airbox = Boolean(asRecord(automaticMesh?.airbox));
  const rawBodyIds = automaticMesh?.body_object_ids;
  const bodyObjectIds = new Set(
    Array.isArray(rawBodyIds)
      ? rawBodyIds.filter(
          (value): value is string => typeof value === "string" && value.trim().length > 0,
        )
      : [],
  );
  return {
    active: airbox || bodyObjectIds.size > 0,
    airbox,
    bodyObjectIds,
  };
}

export function manualAirboxContainmentBlockReason(
  scene: unknown,
  size: readonly [number, number, number],
  center: readonly [number, number, number] = [0, 0, 0],
): string | null {
  const sceneRec = asRecord(scene);
  const objects = Array.isArray(sceneRec?.objects) ? sceneRec.objects : [];
  const boxMin: [number, number, number] = [
    center[0] - size[0] * 0.5,
    center[1] - size[1] * 0.5,
    center[2] - size[2] * 0.5,
  ];
  const boxMax: [number, number, number] = [
    center[0] + size[0] * 0.5,
    center[1] + size[1] * 0.5,
    center[2] + size[2] * 0.5,
  ];
  for (const rawObj of objects) {
    const obj = asRecord(rawObj);
    if (!obj) continue;
    const bounds = computeSceneGeometryBoundsMeters(obj.geometry, obj.transform);
    if (!bounds) continue;
    const outside = [0, 1, 2].some((axis) => {
      const scale = Math.max(
        Math.abs(size[axis]), Math.abs(boxMin[axis]), Math.abs(boxMax[axis]),
        Math.abs(bounds.min[axis]), Math.abs(bounds.max[axis]),
      );
      const roundoff = 8 * Number.EPSILON * scale;
      return bounds.min[axis] < boxMin[axis] - roundoff ||
        bounds.max[axis] > boxMax[axis] + roundoff;
    });
    if (outside) {
      const label =
        (typeof obj.name === "string" && obj.name.trim()) ||
        (typeof obj.id === "string" && obj.id.trim()) ||
        "object";
      const boxDesc = `${formatNmCompact(size[0])}×${formatNmCompact(size[1])}×${formatNmCompact(size[2])} nm`;
      const objDesc = `${formatNmCompact(bounds.size[0])}×${formatNmCompact(bounds.size[1])}×${formatNmCompact(bounds.size[2])} nm`;
      return `Manual Airbox [${boxDesc}] does not enclose object '${label}' (${objDesc}). Increase Manual Box size or switch to Auto padding.`;
    }
  }
  return null;
}

export function hasExplicitDomainMesh(scene: unknown): boolean {
  const study = asRecord(asRecord(scene)?.study);
  return asRecord(study?.shared_domain_mesh_source)?.kind === "explicit";
}

export function femMeshAirboxBlockReason(
  scene: unknown,
  universePolicy: unknown,
  geometryDiagnostics?: unknown,
): string | null {
  const study = asRecord(asRecord(scene)?.study);
  // An imported mesh already defines its air domain. CAD sizing applies to generated meshes.
  if (hasExplicitDomainMesh(scene)) return null;
  const automatic = extractSceneAutomaticMesh(scene);
  if (study?.demag_enabled !== true) {
    if (automatic.airbox) {
      return "Automatic Airbox FEM sizing requires Demagnetization (Hdemag) to be enabled in Global Physics.";
    }
    return null;
  }

  // Check explicit server-side outside-universe diagnostics first.
  const diagRec = asRecord(geometryDiagnostics);
  const diagnostics = Array.isArray(diagRec?.diagnostics) ? diagRec.diagnostics : [];
  for (const rawDiag of diagnostics) {
    const diag = asRecord(rawDiag);
    if (
      diag?.code === "GEOMETRY_OBJECT_OUTSIDE_UNIVERSE" &&
      (diag.severity === "error" || diag.severity === undefined)
    ) {
      const msg =
        typeof diag.message === "string" && diag.message.trim()
          ? diag.message.trim()
          : "Geometry extends outside the declared Airbox / Universe bounds.";
      return `${msg} Increase Manual Box size or switch to Auto padding.`;
    }
  }

  const policy = asRecord(universePolicy);
  const config = asRecord(policy?.config) ?? {};
  const effective = asRecord(policy?.effective_config) ?? {};
  const mode =
    typeof config.mode === "string"
      ? config.mode
      : typeof effective.mode === "string"
        ? effective.mode
        : "auto";
  if (mode === "auto" && automatic.airbox) return null;
  const padding = config.padding ?? effective.padding;
  const size = config.size ?? effective.size;
  if (mode === "manual" && hasFinitePositiveVector(size, true)) {
    const manualSize = asVec3(size)!;
    const manualCenter = asVec3(config.center ?? effective.center) ?? [0, 0, 0];
    return manualAirboxContainmentBlockReason(scene, manualSize, manualCenter);
  }
  if (mode === "auto" && hasFinitePositiveVector(padding, false)) return null;
  return "Demagnetization needs a surrounding Airbox. Set positive Auto padding or define a positive Manual box in Airbox → Mesh Parameters.";
}

function finiteNonZeroNumber(value: unknown): boolean {
  if (typeof value === "number") return Number.isFinite(value) && Math.abs(value) > 0;
  if (typeof value === "string" && value.trim().length > 0) {
    const parsed = Number(value.trim());
    return Number.isFinite(parsed) && Math.abs(parsed) > 0;
  }
  return false;
}

function materialHasAnisotropy(material: unknown): boolean {
  const record = asRecord(material);
  if (!record) return false;
  const props = asRecord(record.properties) ?? record;
  for (const key of [
    "Ku1",
    "ku1",
    "Ku2",
    "ku2",
    "K1",
    "k1",
    "K2",
    "k2",
    "Kc1",
    "kc1",
    "Kc2",
    "kc2",
  ]) {
    if (finiteNonZeroNumber(props[key])) return true;
  }
  const uniaxial = asRecord(props.uniaxial_anisotropy);
  if (
    uniaxial &&
    ["Ku1", "ku1", "K1", "k1", "Ku2", "ku2", "K2", "k2"].some((k) =>
      finiteNonZeroNumber(uniaxial[k]),
    )
  ) {
    return true;
  }
  const cubic = asRecord(props.cubic_anisotropy);
  if (
    cubic &&
    ["K1", "k1", "K2", "k2", "Kc1", "kc1", "Kc2", "kc2"].some((k) =>
      finiteNonZeroNumber(cubic[k]),
    )
  ) {
    return true;
  }
  return false;
}

export function fdmPhysicsBlockReason(scene: unknown): string | null {
  const sceneRecord = asRecord(scene);
  if (!sceneRecord) return null;
  const study = asRecord(sceneRecord.study);
  if (study?.exchange_enabled === true || study?.demag_enabled === true) {
    return null;
  }
  if (finiteNonZeroNumber(study?.rotated_interfacial_dmi)) {
    return null;
  }

  const rawObjects = Array.isArray(sceneRecord.objects) ? sceneRecord.objects : [];
  const magneticObjects = rawObjects
    .map(asRecord)
    .filter((obj): obj is Record<string, unknown> => {
      if (!obj) return false;
      const role = typeof obj.role === "string" ? obj.role.trim().toLowerCase() : "";
      return role === "" || role === "magnet";
    });

  // Non-magnetic (e.g. elastic-only or field-only) scenes don't require magnetic interactions.
  if (rawObjects.length > 0 && magneticObjects.length === 0) {
    return null;
  }

  for (const obj of magneticObjects) {
    const stack = Array.isArray(obj.physics_stack) ? obj.physics_stack : [];
    for (const rawEntry of stack) {
      const entry = asRecord(rawEntry);
      if (!entry) continue;
      if (
        entry.enabled !== false &&
        typeof entry.kind === "string" &&
        entry.kind.trim().length > 0
      ) {
        return null;
      }
    }
  }

  const rawMaterials = Array.isArray(sceneRecord.materials)
    ? sceneRecord.materials
    : [];
  const referencedMaterialIds = new Set(
    magneticObjects
      .map((obj) => (typeof obj.material_ref === "string" ? obj.material_ref.trim() : ""))
      .filter((id) => id.length > 0),
  );
  const materialsToCheck =
    referencedMaterialIds.size > 0
      ? rawMaterials.filter((mat) => {
          const rec = asRecord(mat);
          const id = typeof rec?.id === "string" ? rec.id.trim() : "";
          return id.length > 0 && referencedMaterialIds.has(id);
        })
      : rawMaterials;
  if (materialsToCheck.some(materialHasAnisotropy)) {
    return null;
  }

  return "Enable at least one interaction (for example Exchange or Demag) or material anisotropy in Physics or Study before building the FDM grid.";
}
