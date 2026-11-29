import type {
  JsonObject,
  ObjectInteractionKind,
  ObjectInteractionPatchRequest,
  SceneResource,
} from "@/kernel/api/apiTypes";

export const BACKEND_INTERACTION_IDS = [
  "exchange",
  "demag",
  "zeeman",
  "current_transport",
  "spin_torque",
  "interfacial_dmi",
  "rotated_interfacial_dmi",
  "bulk_dmi",
  "uniaxial_anisotropy",
  "cubic_anisotropy",
  "oersted_field",
  "elasticity",
  "magnetoelastic",
] as const;

export type PhysicsInteractionId = (typeof BACKEND_INTERACTION_IDS)[number];

type InteractionAvailability = "object" | "study" | "deferred";
type InteractionScope =
  | "object_or_region"
  | "global"
  | "global_or_object_or_region";
type InteractionFieldKind = "number" | "select" | "text" | "vector3" | "vector6";

interface InteractionFieldOption {
  label: string;
  value: string;
}

export interface InteractionFieldSpec {
  defaultValue: string | string[];
  description: string;
  id: string;
  kind: InteractionFieldKind;
  label: string;
  options?: InteractionFieldOption[];
  required?: boolean;
  unit: string | null;
}

export interface InteractionSpec {
  availability: InteractionAvailability;
  description: string;
  docsPage?: string;
  fields: readonly InteractionFieldSpec[];
  id: PhysicsInteractionId;
  label: string;
  scope: InteractionScope;
  storage: "object_interaction" | "study" | "planner_deferred";
  writableReason?: string;
}

export type InteractionDiscretization = "fdm" | "fem" | "unknown";

export type InteractionLaneStatus =
  | "supported"
  | "deferred"
  | "unsupported"
  | "unresolved";

export interface InteractionLaneAvailability {
  reason?: string;
  status: InteractionLaneStatus;
}

export interface PhysicsInteractionDraft {
  enabled: boolean;
  id: PhysicsInteractionId;
  present: boolean;
  values: Record<string, string | string[]>;
}

export type ObjectInteractionPatchResult =
  | { error: string }
  | { patch: ObjectInteractionPatchRequest };

export type StudyInteractionPatchResult =
  | { error: string }
  | { patch: JsonObject };

const DEMAG_METHOD_OPTIONS: InteractionFieldOption[] = [
  { label: "Auto", value: "auto" },
  { label: "FEM Poisson Robin airbox", value: "poisson_robin" },
  { label: "FEM Poisson Dirichlet airbox", value: "poisson_dirichlet" },
  { label: "FEM BEM", value: "bem" },
  { label: "FEM/BEM Fredkin-Koehler (no airbox)", value: "fredkin_koehler" },
  { label: "FEM FMM", value: "fmm" },
  { label: "FDM multilayer convolution", value: "multilayer_convolution" },
];

const FDM_DEMAG_METHOD_OPTIONS: InteractionFieldOption[] = [
  { label: "Auto", value: "auto" },
  { label: "FDM single-grid demag", value: "single_grid" },
  { label: "FDM multilayer convolution", value: "multilayer_convolution" },
];

const FEM_DEMAG_METHOD_OPTIONS = DEMAG_METHOD_OPTIONS.filter(
  (option) => option.value !== "multilayer_convolution",
);

const ROTATED_DMI_EXCHANGE_ERROR =
  "RotatedInterfacialDmi with open magnetic boundaries requires Exchange for the coupled natural boundary condition";

const DEMAG_METHOD_VALUES_BY_LANE: Record<
  Exclude<InteractionDiscretization, "unknown">,
  readonly string[]
> = {
  fdm: FDM_DEMAG_METHOD_OPTIONS.map((option) => option.value),
  fem: FEM_DEMAG_METHOD_OPTIONS.map((option) => option.value),
};

const FDM_UNSUPPORTED_INTERACTIONS = new Set<PhysicsInteractionId>([]);

const INTERACTION_SPECS: readonly InteractionSpec[] = [
  {
    availability: "study",
    description:
      "Nearest-neighbour exchange stiffness. The numeric A value is owned by assigned materials; this switch controls whether exchange contributes to H_eff for the authored problem.",
    docsPage: "physics/interactions/exchange/index.html",
    fields: [],
    id: "exchange",
    label: "Exchange",
    scope: "global",
    storage: "study",
  },
  {
    availability: "study",
    description:
      "Magnetostatic self-interaction. Fullmag treats demagnetization as a global study-level interaction because the field couples all magnetic bodies through the air or convolution domain.",
    docsPage: "physics/interactions/demagnetization/index.html",
    fields: [
      {
        defaultValue: "auto",
        description:
          "Requested demag realization. Unsupported future methods remain visible for provenance but may be rejected by the planner.",
        id: "method",
        kind: "select",
        label: "Method",
        options: DEMAG_METHOD_OPTIONS,
        unit: null,
      },
    ],
    id: "demag",
    label: "Demagnetization",
    scope: "global",
    storage: "study",
  },
  {
    availability: "study",
    description:
      "Uniform externally applied magnetic flux density. The Python/script surface expresses this as B_ext in tesla; the planner converts to H_ext where required by a backend.",
    docsPage: "physics/interactions/zeeman/index.html",
    fields: [
      {
        defaultValue: ["0", "0", "0"],
        description: "Uniform external flux density vector [Bx, By, Bz].",
        id: "field",
        kind: "vector3",
        label: "B_ext",
        required: true,
        unit: "T",
      },
    ],
    id: "zeeman",
    label: "Zeeman field",
    scope: "global",
    storage: "study",
  },
  {
    availability: "study",
    description:
      "Typed electric-current transport source used by STT and Oersted authoring workflows. Prescribed density is executable where supported; Ohmic Poisson remains a semantic authoring contract until its runtime lane is qualified.",
    docsPage: "physics/interactions/spin-transfer-torque/index.html",
    fields: [
      {
        defaultValue: "drive",
        description: "Stable current source name.",
        id: "name",
        kind: "text",
        label: "Name",
        required: true,
        unit: null,
      },
      {
        defaultValue: "prescribed_density",
        description:
          "Current transport realization. Prescribed density is executable in supported lanes; Ohmic Poisson is semantic-only/deferred.",
        id: "model",
        kind: "select",
        label: "Model",
        options: [
          { label: "Prescribed current density", value: "prescribed_density" },
          { label: "Ohmic Poisson", value: "ohmic_poisson" },
        ],
        unit: null,
      },
      {
        defaultValue: "",
        description: "Region where current transport is solved or prescribed.",
        id: "solve_region",
        kind: "text",
        label: "Solve region",
        unit: null,
      },
      {
        defaultValue: ["0", "0", "0"],
        description: "Prescribed electric current density vector.",
        id: "current_density",
        kind: "vector3",
        label: "j",
        unit: "A/m^2",
      },
      {
        defaultValue: "0",
        description: "Electrical conductivity for Ohmic transport.",
        id: "conductivity_s_per_m",
        kind: "number",
        label: "sigma",
        unit: "S/m",
      },
    ],
    id: "current_transport",
    label: "Electric current",
    scope: "global_or_object_or_region",
    storage: "study",
  },
  {
    availability: "study",
    description:
      "Typed source-bound Slonczewski, Zhang-Li, and prescribed spin-orbit torque authoring. Unsupported future variants are rejected without mutating the scene.",
    docsPage: "physics/interactions/spin-transfer-torque/index.html",
    fields: [
      {
        defaultValue: "slonczewski",
        description: "Spin torque model.",
        id: "model",
        kind: "select",
        label: "Model",
        options: [
          { label: "Slonczewski STT", value: "slonczewski" },
          { label: "Zhang-Li STT", value: "zhang_li" },
          { label: "Interface CPP", value: "interface_cpp" },
          { label: "Drift diffusion", value: "drift_diffusion" },
          { label: "Spin-orbit torque", value: "spin_orbit_torque" },
        ],
        unit: null,
      },
      {
        defaultValue: "",
        description:
          "Optional named CurrentTransport source. When empty, inline current-density fields define the drive where supported.",
        id: "current_source",
        kind: "text",
        label: "Current source",
        unit: null,
      },
      {
        defaultValue: ["0", "0", "0"],
        description: "Inline electric current density for torque models.",
        id: "current_density",
        kind: "vector3",
        label: "j",
        unit: "A/m^2",
      },
      {
        defaultValue: ["0", "0", "1"],
        description: "Spin polarization direction.",
        id: "spin_polarization",
        kind: "vector3",
        label: "p",
        unit: null,
      },
      {
        defaultValue: "0.4",
        description: "Torque degree/efficiency parameter.",
        id: "degree",
        kind: "number",
        label: "Degree",
        unit: "1",
      },
      {
        defaultValue: "0",
        description: "Nonadiabatic Zhang-Li beta parameter.",
        id: "beta",
        kind: "number",
        label: "Beta",
        unit: "1",
      },
    ],
    id: "spin_torque",
    label: "Spin torque",
    scope: "object_or_region",
    storage: "study",
  },
  {
    availability: "object",
    description:
      "Interfacial Dzyaloshinskii-Moriya interaction. The editable control room path currently stores the interfacial D constant on the object interaction entry.",
    docsPage: "physics/interactions/dmi/interfacial.html",
    fields: [
      {
        defaultValue: "1e-3",
        description: "Interfacial DMI constant.",
        id: "dind",
        kind: "number",
        label: "D_ind",
        required: true,
        unit: "J/m^2",
      },
    ],
    id: "interfacial_dmi",
    label: "Interfacial DMI",
    scope: "object_or_region",
    storage: "object_interaction",
  },
  {
    availability: "study",
    description:
      "Göbel rotated interfacial DMI with D21 = D32 = D for in-plane bimerons.",
    docsPage: "physics/interactions/dmi/rotated-interfacial.html",
    fields: [
      {
        defaultValue: "0.003",
        description: "Signed rotated interfacial DMI coefficient.",
        id: "d",
        kind: "number",
        label: "D",
        required: true,
        unit: "J/m^2",
      },
    ],
    id: "rotated_interfacial_dmi",
    label: "Rotated interfacial DMI",
    scope: "global",
    storage: "study",
  },
  {
    availability: "study",
    description:
      "Bulk DMI is implemented in execution backends and ProblemIR, but the current scene authoring stack does not yet have a safe Python/UI round-trip path.",
    docsPage: "physics/interactions/dmi/bulk.html",
    fields: [
      {
        defaultValue: "0",
        description: "Bulk DMI constant.",
        id: "d_bulk",
        kind: "number",
        label: "D_bulk",
        unit: "J/m^2",
      },
    ],
    id: "bulk_dmi",
    label: "Bulk DMI",
    scope: "object_or_region",
    storage: "planner_deferred",
    writableReason:
      "Bulk DMI is backend-supported but not yet writable from the control room.",
  },
  {
    availability: "object",
    description:
      "Uniaxial anisotropy with a user-defined easy axis. K values are energy densities in SI units.",
    docsPage: "physics/interactions/anisotropy/uniaxial.html",
    fields: [
      {
        defaultValue: "0",
        description: "First-order uniaxial anisotropy constant.",
        id: "ku1",
        kind: "number",
        label: "K_u1",
        required: true,
        unit: "J/m^3",
      },
      {
        defaultValue: "0",
        description: "Second-order uniaxial anisotropy constant when supported.",
        id: "ku2",
        kind: "number",
        label: "K_u2",
        unit: "J/m^3",
      },
      {
        defaultValue: ["0", "0", "1"],
        description: "Easy-axis direction. The backend normalizes the vector.",
        id: "axis",
        kind: "vector3",
        label: "Axis",
        required: true,
        unit: null,
      },
    ],
    id: "uniaxial_anisotropy",
    label: "Uniaxial anisotropy",
    scope: "object_or_region",
    storage: "object_interaction",
  },
  {
    availability: "deferred",
    description:
      "Cubic anisotropy is available in backend plan/runtime structures, but control-room authoring needs canonical material/region round-trip before edits are safe.",
    docsPage: "physics/interactions/anisotropy/cubic.html",
    fields: [
      {
        defaultValue: "0",
        description: "First cubic anisotropy constant.",
        id: "kc1",
        kind: "number",
        label: "K_c1",
        unit: "J/m^3",
      },
      {
        defaultValue: "0",
        description: "Second cubic anisotropy constant.",
        id: "kc2",
        kind: "number",
        label: "K_c2",
        unit: "J/m^3",
      },
      {
        defaultValue: "0",
        description: "Third cubic anisotropy constant.",
        id: "kc3",
        kind: "number",
        label: "K_c3",
        unit: "J/m^3",
      },
      {
        defaultValue: ["1", "0", "0"],
        description: "First cubic crystal axis.",
        id: "axis1",
        kind: "vector3",
        label: "Axis 1",
        unit: null,
      },
      {
        defaultValue: ["0", "1", "0"],
        description: "Second cubic crystal axis.",
        id: "axis2",
        kind: "vector3",
        label: "Axis 2",
        unit: null,
      },
    ],
    id: "cubic_anisotropy",
    label: "Cubic anisotropy",
    scope: "object_or_region",
    storage: "planner_deferred",
    writableReason:
      "Cubic anisotropy is backend-supported but not yet writable from the control room.",
  },
  {
    availability: "study",
    description:
      "Typed Oersted field authoring from a named current-transport source or an analytic cylindrical conductor.",
    docsPage: "physics/interactions/oersted-field/index.html",
    fields: [
      {
        defaultValue: "current_transport",
        description:
          "Regional source model. Current transport binds to a solve_region, antenna sources describe RF field drives, and point sources remain a planned source resource.",
        id: "source_mode",
        kind: "select",
        label: "Source mode",
        options: [
          { label: "Current transport solve region", value: "current_transport" },
          { label: "Antenna field source", value: "antenna_field_source" },
          { label: "Point source", value: "point_source" },
        ],
        unit: null,
      },
      {
        defaultValue: "",
        description:
          "Named magnetic or current-carrying region that owns the local source.",
        id: "region_id",
        kind: "text",
        label: "Region ID",
        unit: null,
      },
      {
        defaultValue: "drive",
        description:
          "Stable source name used by current_modules and OerstedField(source=...).",
        id: "source_name",
        kind: "text",
        label: "Source name",
        unit: null,
      },
      {
        defaultValue: ["0", "0", "0"],
        description:
          "Prescribed current density for current_transport source mode.",
        id: "current_density",
        kind: "vector3",
        label: "j",
        unit: "A/m^2",
      },
      {
        defaultValue: "0",
        description: "Current through the source conductor.",
        id: "current",
        kind: "number",
        label: "I",
        unit: "A",
      },
      {
        defaultValue: "0",
        description: "Cylindrical source radius.",
        id: "radius",
        kind: "number",
        label: "Radius",
        unit: "m",
      },
      {
        defaultValue: ["0", "0", "1"],
        description: "Current-flow axis.",
        id: "axis",
        kind: "vector3",
        label: "Axis",
        unit: null,
      },
    ],
    id: "oersted_field",
    label: "Oersted field",
    scope: "global_or_object_or_region",
    storage: "study",
  },
  {
    availability: "object",
    description:
      "Linear continuum elasticity attached to ferromagnetic or non-magnetic mechanical bodies (stiffness tensor, mass density, crystal orientation SO(3), and damping).",
    docsPage: "physics/interactions/magnetoelastic/index.html",
    fields: [
      {
        defaultValue: "cubic",
        description: "Crystal symmetry class of the elastic stiffness tensor.",
        id: "symmetry",
        kind: "select",
        label: "Symmetry",
        options: [
          { label: "Isotropic", value: "isotropic" },
          { label: "Cubic", value: "cubic" },
          { label: "Hexagonal", value: "hexagonal" },
          { label: "Trigonal (3m)", value: "trigonal_3m" },
          { label: "Tetragonal (4/mmm)", value: "tetragonal_4mmm" },
          { label: "Orthorhombic", value: "orthorhombic" },
          { label: "Anisotropic Voigt (21)", value: "anisotropic_voigt_21" },
        ],
        unit: null,
      },
      {
        defaultValue: "5170",
        description: "Mass density rho > 0.",
        id: "density_kg_m3",
        kind: "number",
        label: "Density",
        required: true,
        unit: "kg/m^3",
      },
      {
        defaultValue: "269e9",
        description: "Longitudinal elastic stiffness C11.",
        id: "c11_pa",
        kind: "number",
        label: "C11",
        required: true,
        unit: "Pa",
      },
      {
        defaultValue: "107.7e9",
        description: "Off-diagonal elastic stiffness C12.",
        id: "c12_pa",
        kind: "number",
        label: "C12",
        required: true,
        unit: "Pa",
      },
      {
        defaultValue: "76.4e9",
        description: "Shear elastic stiffness C44.",
        id: "c44_pa",
        kind: "number",
        label: "C44",
        required: true,
        unit: "Pa",
      },
    ],
    id: "elasticity",
    label: "Elasticity",
    scope: "object_or_region",
    storage: "object_interaction",
  },
  {
    availability: "object",
    description:
      "Bidirectional magnetoelastic and Melcher magnetorotational coupling attached to ferromagnetic bodies across FDM and FEM lanes.",
    docsPage: "physics/interactions/magnetoelastic/index.html",
    fields: [
      {
        defaultValue: "cubic",
        description: "Magnetostriction coupling law symmetry.",
        id: "law_kind",
        kind: "select",
        label: "Coupling law",
        options: [
          { label: "Cubic (B1, B2)", value: "cubic" },
          { label: "Isotropic (lambda_s)", value: "isotropic" },
          { label: "Hexagonal (B1..B4)", value: "hexagonal" },
        ],
        unit: null,
      },
      {
        defaultValue: "3.48e5",
        description: "First magnetoelastic coupling constant B1.",
        id: "b1",
        kind: "number",
        label: "B1",
        unit: "Pa",
      },
      {
        defaultValue: "6.96e5",
        description: "Second magnetoelastic coupling constant B2.",
        id: "b2",
        kind: "number",
        label: "B2",
        unit: "Pa",
      },
    ],
    id: "magnetoelastic",
    label: "Magnetoelastic",
    scope: "object_or_region",
    storage: "object_interaction",
  },
];

export function allInteractionSpecs(): readonly InteractionSpec[] {
  return INTERACTION_SPECS;
}

export function normalizeInteractionDiscretization(
  value: unknown,
): InteractionDiscretization {
  if (typeof value !== "string") return "unknown";
  const normalized = value.trim().toLowerCase();
  if (normalized === "fdm") return "fdm";
  if (normalized === "fem") return "fem";
  return "unknown";
}

/**
 * Return the interaction catalog for a resolved lane. An unresolved lane has
 * no editable catalog: showing the FEM catalog while the runtime lane is
 * unknown would make a later command mutate the wrong physical realization.
 */
export function interactionSpecsForDiscretization(
  discretization: InteractionDiscretization,
): readonly InteractionSpec[] {
  if (discretization === "unknown") return [];
  return INTERACTION_SPECS.flatMap((spec) => {
    if (interactionAvailabilityForDiscretization(spec.id, discretization).status === "unsupported") return [];
    if (spec.id !== "demag") return [spec];
    return [{
      ...spec,
      fields: spec.fields.map((field) =>
        field.id === "method"
          ? {
              ...field,
              options:
                discretization === "fdm"
                  ? FDM_DEMAG_METHOD_OPTIONS
                  : FEM_DEMAG_METHOD_OPTIONS,
            }
          : field,
      ),
    }];
  });
}

export function interactionAvailabilityForDiscretization(
  id: PhysicsInteractionId,
  discretization: InteractionDiscretization,
): InteractionLaneAvailability {
  if (discretization === "unknown") {
    return {
      reason:
        "Physics interaction lane is unresolved; resolve FDM or FEM before editing.",
      status: "unresolved",
    };
  }
  const spec = findInteractionSpec(id);
  if (!spec) {
    return {
      reason: `Interaction '${id}' is not available for ${discretization.toUpperCase()}.`,
      status: "unsupported",
    };
  }
  if (discretization === "fdm" && FDM_UNSUPPORTED_INTERACTIONS.has(id)) {
    return {
      reason:
        "Magnetoelastic coupling is not applicable to the executable FDM lane; use a qualified FEM lane.",
      status: "unsupported",
    };
  }
  if (spec.availability === "deferred") {
    return {
      reason: spec.writableReason ?? `${spec.label} authoring is deferred.`,
      status: "deferred",
    };
  }
  return { status: "supported" };
}

export function validateInteractionDraftForDiscretization(
  draft: PhysicsInteractionDraft,
  discretization: InteractionDiscretization,
): { error: string } | null {
  const availability = interactionAvailabilityForDiscretization(
    draft.id,
    discretization,
  );
  if (availability.status !== "supported") {
    return { error: availability.reason ?? "Interaction is not available." };
  }
  if (draft.id !== "demag") return null;

  const method = stringValue(draft.values.method, "auto");
  const allowed =
    discretization === "unknown"
      ? []
      : DEMAG_METHOD_VALUES_BY_LANE[discretization];
  if (allowed.includes(method)) return null;
  const laneLabel = discretization.toUpperCase();
  const allowedLabel =
    allowed.length > 1
      ? `${allowed.slice(0, -1).join(", ")}, or ${allowed.at(-1)}`
      : allowed[0] ?? "auto";
  return {
    error:
      `Demagnetization method '${method}' is not applicable to ${laneLabel}; choose ${allowedLabel}.`,
  };
}

export function findInteractionSpec(
  id: PhysicsInteractionId,
  objectId?: string | null,
): InteractionSpec | undefined {
  const spec = INTERACTION_SPECS.find((spec) => spec.id === id);
  return spec && id === "exchange" && objectId
    ? {
        ...spec,
        availability: "object",
        description: "Exchange module of the selected magnetic object. The assigned material owns A; the global Study Exchange switch remains separate.",
        scope: "object_or_region",
        storage: "object_interaction",
      }
    : spec;
}

export function writableObjectInteractionIds(): ObjectInteractionKind[] {
  const ids: ObjectInteractionKind[] = [];
  for (const spec of INTERACTION_SPECS) {
    if (spec.storage === "object_interaction" && isObjectInteractionKind(spec.id)) {
      ids.push(spec.id);
    }
  }
  return ids;
}

export function defaultDraftForInteraction(
  id: PhysicsInteractionId,
): PhysicsInteractionDraft {
  const spec = requireInteractionSpec(id);
  return {
    enabled: true,
    id,
    present: spec.availability !== "deferred",
    values: Object.fromEntries(
      spec.fields.map((field) => [field.id, field.defaultValue]),
    ),
  };
}

export function draftFromObjectInteractionResource(
  id: ObjectInteractionKind,
  params: JsonObject,
  present: boolean,
  enabled: boolean,
): PhysicsInteractionDraft {
  const base = defaultDraftForInteraction(id);
  return {
    ...base,
    enabled: present ? enabled : base.enabled,
    present,
    values: {
      ...base.values,
      ...valuesFromParams(id, params),
    },
  };
}

export function buildObjectInteractionPatchFromDraft(
  draft: PhysicsInteractionDraft,
  scene?: SceneResource | null,
  objectId?: string | null,
): ObjectInteractionPatchResult {
  const spec = findInteractionSpec(draft.id, objectId) ?? requireInteractionSpec(draft.id);
  if (
    (draft.id === "interfacial_dmi" || draft.id === "bulk_dmi") &&
    draft.enabled &&
    draft.present &&
    studyHasRotatedDmi(scene)
  ) {
    return {
      error:
        `Object-scoped ${draft.id} conflicts with active study-level rotated interfacial DMI. ` +
        "Disable or remove the study-level term before applying the object-scoped DMI.",
    };
  }
  if (spec.storage !== "object_interaction" || !isObjectInteractionKind(draft.id)) {
    return { error: deferredMessage(spec) };
  }
  if (!draft.present && (draft.id === "exchange" || draft.id === "demag")) {
    return { error: `${spec.label} is required and cannot be removed.` };
  }

  const paramsResult = objectParamsFromDraft(draft);
  if ("error" in paramsResult) return paramsResult;

  return {
    patch: {
      enabled: draft.enabled,
      params: paramsResult.params,
      present: draft.present,
    },
  };
}

export function buildStudyInteractionPatchFromDraft(
  draft: PhysicsInteractionDraft,
  scene?: SceneResource | null,
): StudyInteractionPatchResult {
  const spec = requireInteractionSpec(draft.id);
  if (spec.storage !== "study") {
    return { error: deferredMessage(spec) };
  }
  if (draft.id === "demag") {
    const method = stringValue(draft.values.method, "auto");
    return {
      patch: {
        study: {
          demag_enabled: draft.enabled && draft.present,
          demag_realization: method === "auto" ? null : method,
        },
      },
    };
  }
  if (draft.id === "exchange") {
    if (
      (!draft.enabled || !draft.present) &&
      activeStudyRotatedDmi(scene)
    ) {
      return { error: ROTATED_DMI_EXCHANGE_ERROR };
    }
    return {
      patch: {
        study: {
          exchange_enabled: draft.enabled && draft.present,
        },
      },
    };
  }
  if (draft.id === "zeeman") {
    const field = parseVector(draft.values.field, 3, "B_ext");
    if ("error" in field) return field;
    return {
      patch: {
        study: {
          external_field: draft.enabled && draft.present ? field.value : null,
        },
      },
    };
  }
  if (draft.id === "rotated_interfacial_dmi") {
    if (!draft.enabled || !draft.present) {
      return {
        patch: {
          study: {
            rotated_interfacial_dmi: null,
            ...((scene?.study as Record<string, unknown> | undefined)?.rotated_interfacial_dmi_object_ids != null
              ? { rotated_interfacial_dmi_object_ids: null }
              : {}),
          },
        },
      };
    }
    const conflictingInteraction = activeObjectScopedDmi(scene);
    if (conflictingInteraction) {
      return {
        error:
          `Rotated interfacial DMI conflicts with active object-scoped ${conflictingInteraction}. ` +
          "Disable or remove the object-scoped DMI before applying the study-level term.",
      };
    }
    const d = parseNumber(draft.values.d, "D");
    if ("error" in d) return d;
    if (d.value !== 0 && studyExchangeExplicitlyDisabled(scene)) {
      return { error: ROTATED_DMI_EXCHANGE_ERROR };
    }
    return {
      patch: {
        study: {
          rotated_interfacial_dmi:
            draft.enabled && draft.present ? d.value : null,
        },
      },
    };
  }
  return { error: deferredMessage(spec) };
}

function activeObjectScopedDmi(
  scene: SceneResource | null | undefined,
): "interfacial_dmi" | "bulk_dmi" | null {
  if (!Array.isArray(scene?.objects)) return null;

  for (const object of scene.objects) {
    const role = (object as Record<string, unknown>).role;
    if (typeof role === "string" && role !== "magnet") continue;
    if (!Array.isArray(object.physics_stack)) continue;
    for (const entry of object.physics_stack) {
      if (!entry || typeof entry !== "object") continue;
      const record = entry as Record<string, unknown>;
      const kind = record.kind;
      if (
        (kind === "interfacial_dmi" || kind === "bulk_dmi") &&
        record.enabled !== false
      ) {
        return kind;
      }
    }
  }

  return null;
}

function activeStudyRotatedDmi(scene: SceneResource | null | undefined): boolean {
  const value = studyRotatedDmiValue(scene);
  return value !== null && value !== 0;
}

/**
 * The IR treats a present rotated-DMI term as occupying the study-level DMI
 * channel even when its coefficient is zero.  Keep that presence check
 * separate from the nonzero check used for the coupled Exchange boundary
 * requirement, so the UI cannot create a conventional/rotated term conflict
 * that the server will reject later.
 */
function studyHasRotatedDmi(scene: SceneResource | null | undefined): boolean {
  return studyRotatedDmiValue(scene) !== null;
}

function studyRotatedDmiValue(
  scene: SceneResource | null | undefined,
): number | null {
  const study = scene?.study;
  if (!study || typeof study !== "object" || Array.isArray(study)) return null;
  const value = (study as Record<string, unknown>).rotated_interfacial_dmi;
  if (typeof value === "number") return Number.isFinite(value) ? value : null;
  if (typeof value === "string" && value.trim() !== "") {
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

function studyExchangeExplicitlyDisabled(
  scene: SceneResource | null | undefined,
): boolean {
  const study = scene?.study;
  if (!study || typeof study !== "object" || Array.isArray(study)) return false;
  const value = (study as Record<string, unknown>).exchange_enabled;
  return value === false ||
    (typeof value === "string" && value.trim().toLowerCase() === "false");
}

function valuesFromParams(
  id: ObjectInteractionKind,
  params: JsonObject,
): Record<string, string | string[]> {
  if (id === "interfacial_dmi") {
    return { dind: stringValue(params.dind, "1e-3") };
  }
  if (id === "uniaxial_anisotropy") {
    return {
      axis: vectorValue(params.axis, ["0", "0", "1"], 3),
      ku1: stringValue(params.ku1, "0"),
      ku2: stringValue(params.ku2, "0"),
    };
  }
  if (id === "elasticity") {
    const stiffness =
      params.stiffness && typeof params.stiffness === "object" && !Array.isArray(params.stiffness)
        ? (params.stiffness as JsonObject)
        : {};
    return {
      symmetry: stringValue(stiffness.symmetry, "cubic"),
      density_kg_m3: stringValue(params.density_kg_m3, "5170"),
      c11_pa: stringValue(stiffness.c11_pa, "269e9"),
      c12_pa: stringValue(stiffness.c12_pa, "107.7e9"),
      c44_pa: stringValue(stiffness.c44_pa, "76.4e9"),
    };
  }
  if (id === "magnetoelastic") {
    const law =
      params.law && typeof params.law === "object" && !Array.isArray(params.law)
        ? (params.law as JsonObject)
        : {};
    return {
      law_kind: stringValue(law.kind, "cubic"),
      b1: stringValue(law.b1 ?? params.b1, "3.48e5"),
      b2: stringValue(law.b2 ?? params.b2, "6.96e5"),
    };
  }
  return {};
}

function objectParamsFromDraft(
  draft: PhysicsInteractionDraft,
): { error: string } | { params: JsonObject } {
  if (draft.id === "interfacial_dmi") {
    const dind = parseNumber(draft.values.dind, "D_ind");
    if ("error" in dind) return dind;
    return { params: { dind: dind.value } };
  }
  if (draft.id === "uniaxial_anisotropy") {
    const ku1 = parseNumber(draft.values.ku1, "K_u1");
    if ("error" in ku1) return ku1;
    const ku2 = parseNumber(draft.values.ku2, "K_u2", { allowEmpty: true });
    if ("error" in ku2) return ku2;
    const axis = parseVector(draft.values.axis, 3, "Axis");
    if ("error" in axis) return axis;
    return {
      params: {
        axis: axis.value,
        ku1: ku1.value,
        ku2: ku2.value,
      },
    };
  }
  if (draft.id === "elasticity") {
    const density = parseNumber(draft.values.density_kg_m3, "Density");
    if ("error" in density) return density;
    if (density.value <= 0) return { error: "Density must be strictly positive." };
    const c11 = parseNumber(draft.values.c11_pa, "C11");
    if ("error" in c11) return c11;
    const c12 = parseNumber(draft.values.c12_pa, "C12");
    if ("error" in c12) return c12;
    const c44 = parseNumber(draft.values.c44_pa, "C44");
    if ("error" in c44) return c44;
    const symmetry = stringValue(draft.values.symmetry, "cubic");
    const stiffness: JsonObject =
      symmetry === "isotropic"
        ? { symmetry: "isotropic", lambda_pa: c12.value, mu_pa: c44.value }
        : { symmetry: "cubic", c11_pa: c11.value, c12_pa: c12.value, c44_pa: c44.value };
    return {
      params: {
        density_kg_m3: density.value,
        stiffness,
        damping: { kind: "none" },
        thermal_bath_enabled: false,
      },
    };
  }
  if (draft.id === "magnetoelastic") {
    const b1 = parseNumber(draft.values.b1, "B1");
    if ("error" in b1) return b1;
    const b2 = parseNumber(draft.values.b2, "B2");
    if ("error" in b2) return b2;
    const lawKind = stringValue(draft.values.law_kind, "cubic");
    const law: JsonObject =
      lawKind === "isotropic"
        ? { kind: "isotropic", name: "magnetoelastic", lambda_s: b1.value }
        : { kind: "cubic", name: "magnetoelastic", b1: b1.value, b2: b2.value };
    return {
      params: {
        law,
        include_lattice_rotation: true,
        anisotropy_reference: "stress_free",
      },
    };
  }
  return { params: {} };
}

function requireInteractionSpec(id: PhysicsInteractionId): InteractionSpec {
  const spec = findInteractionSpec(id);
  if (!spec) throw new Error(`Unknown physics interaction: ${id}`);
  return spec;
}

function deferredMessage(spec: InteractionSpec): string {
  return (
    spec.writableReason ??
    `${spec.label} is not writable from the current control-room authoring surface.`
  );
}

function isObjectInteractionKind(id: string): id is ObjectInteractionKind {
  return (
    id === "exchange" ||
    id === "demag" ||
    id === "interfacial_dmi" ||
    id === "uniaxial_anisotropy" ||
    id === "elasticity" ||
    id === "magnetoelastic"
  );
}

function parseNumber(
  value: string | string[] | undefined,
  label: string,
  options: { allowEmpty?: boolean } = {},
): { error: string } | { value: number } {
  const raw = Array.isArray(value) ? value[0] : value;
  if ((raw === undefined || raw.trim() === "") && options.allowEmpty) {
    return { value: 0 };
  }
  const parsed = Number(raw);
  if (!Number.isFinite(parsed)) {
    return { error: `${label} must be a finite number.` };
  }
  return { value: parsed };
}

function parseVector(
  value: string | string[] | undefined,
  expectedLength: number,
  label: string,
): { error: string } | { value: number[] } {
  const values = Array.isArray(value)
    ? value
    : typeof value === "string"
      ? value.split(",")
      : [];
  if (values.length !== expectedLength) {
    return {
      error: `${label} must contain exactly ${expectedLength} numeric values.`,
    };
  }
  const parsed = values.map((entry) => Number(entry));
  if (!parsed.every(Number.isFinite)) {
    return {
      error: `${label} must contain exactly ${expectedLength} numeric values.`,
    };
  }
  return { value: parsed };
}

function stringValue(
  value: unknown,
  fallback: string,
): string {
  if (Array.isArray(value)) return value[0] ?? fallback;
  if (typeof value === "number" || typeof value === "boolean") return String(value);
  return typeof value === "string" ? value : fallback;
}

function vectorValue(
  value: unknown,
  fallback: string[],
  expectedLength: number,
): string[] {
  if (!Array.isArray(value) || value.length !== expectedLength) return fallback;
  return value.map((entry) => String(entry));
}
