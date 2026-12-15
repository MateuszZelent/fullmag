import type {
  FieldCatalogResource,
  MaterialClass,
  QuantityCatalogResource,
} from "./apiTypes";
import { isElasticSolidRole } from "@/shared/domain/physics/objectMagneticModel";

import {
  isFlowMajorTensorDescriptor,
  isSymmetricVoigt6TensorDescriptor,
  normalizeTensorProjection,
  tensorProjectionOptions,
  tensorProjectionOutputKind,
} from "./tensorFieldProjection";

export type FieldCatalogQuantity = FieldCatalogResource["quantities"][number];
export type QuantityCatalogEntry = QuantityCatalogResource["quantities"][number];

export function quantityCatalogEntrySupportsSpatialVisualization(
  quantity: QuantityCatalogEntry,
  projection?: unknown,
): boolean {
  const resolved = quantity.resolved_capability;
  const tensor = quantity.shape === "tensor_field" || quantity.tensor != null || quantity.n_comp === 9 || quantity.n_comp === 6;
  if (tensor || normalizeTensorProjection(projection) !== null) {
    const token = normalizeTensorProjection(projection);
    const validDescriptor =
      isFlowMajorTensorDescriptor(quantity.tensor) ||
      isSymmetricVoigt6TensorDescriptor(quantity.tensor);
    if (!tensor || !validDescriptor || !token ||
      resolved?.provider !== "available" || resolved.request !== "field_vector" ||
      resolveCanonicalQuantityId(resolved.quantity_id) !== resolveCanonicalQuantityId(quantity.id) ||
      !["materialized", "pending", "unmaterialized"].includes(resolved.materialization)) return false;
    const kind = tensorProjectionOutputKind(token);
    const matches = (resolved.projections ?? []).filter((entry) => entry.token === token);
    return matches.length === 1 && matches[0].render === "renderable" &&
      matches[0].publication === "interactive" &&
      matches[0].components === (kind === "vector" ? 3 : 1) &&
      matches[0].output_shape === (kind === "vector" ? "vector_field" : "spatial_scalar");
  }
  if (resolved) {
    const providerBackedRead =
      resolved.provider === "available" &&
      resolved.request === "field_vector" &&
      resolved.render === "renderable" &&
      resolved.publication === "interactive" &&
      resolved.materialization !== "legacy_unverified";
    const preparedInitialMagnetizationRead =
      quantity.id === "m" &&
      quantity.domain === "magnetic_only" &&
      quantity.shape === "vector_field" &&
      quantity.location === "node" &&
      quantity.n_comp === 3 &&
      quantity.capability_state === "unsupported" &&
      quantity.solver_capability === "unsupported" &&
      quantity.requestable &&
      !quantity.materializable &&
      quantity.renderable &&
      quantity.interactive_preview &&
      quantity.supports_preview_3d &&
      quantity.publication_state === "interactive" &&
      resolved.quantity_id === "m" &&
      resolved.provider === "unavailable" &&
      resolved.reason_code === "prepared_initial_state" &&
      typeof resolved.lane === "string" &&
      resolved.lane.trim().length > 0 &&
      resolved.scope === "magnetic_only" &&
      resolved.request === "field_vector" &&
      resolved.materialization === "materialized" &&
      resolved.render === "renderable" &&
      resolved.publication === "interactive" &&
      resolved.carriers.some(
        (carrier) =>
          carrier.carrier_id.length > 0 &&
          carrier.carrier_fingerprint.length > 0 &&
          carrier.components === 3 &&
          carrier.indexing === "node" &&
          carrier.scope === "full" &&
          carrier.scope_kind === "full" &&
          carrier.view === "3D" &&
          carrier.payload_state === "current",
      );

    // The prepared initial m publication is readable from its current carrier
    // even while solver/provider capability remains unavailable.
    return providerBackedRead || preparedInitialMagnetizationRead;
  }
  return (
    quantity.solver_capability === "supported" &&
    quantity.requestable &&
    quantity.renderable &&
    quantity.materializable &&
    quantity.interactive_preview &&
    quantity.supports_preview_3d &&
    quantity.location !== "global"
  );
}

/** Options are granted by the resolved catalog; tensor metadata alone grants none. */
export function quantityCatalogEntrySpatialProjections(quantity: QuantityCatalogEntry | null | undefined) {
  return quantity ? tensorProjectionOptions(quantity.tensor).filter(
    (option) => quantityCatalogEntrySupportsSpatialVisualization(quantity, option.value),
  ) : [];
}

export function quantityCatalogEntrySupportsAnySpatialVisualization(quantity: QuantityCatalogEntry): boolean {
  return quantityCatalogEntrySupportsSpatialVisualization(quantity) ||
    quantityCatalogEntrySpatialProjections(quantity).length > 0;
}

export function quantityCatalogEntrySupportsAnyAirboxVisualization(quantity: QuantityCatalogEntry): boolean {
  return quantity.domain === "full_domain" && quantityCatalogEntrySupportsAnySpatialVisualization(quantity);
}

/**
 * The resolved plan provides the quantity, but no accepted run has produced
 * it yet and the runtime cannot compute it for the prepared state. Pickers
 * list it disabled instead of hiding it or requesting a Compute that fails.
 */
export function quantityCatalogEntryAwaitsAcceptedState(
  quantity: QuantityCatalogEntry,
): boolean {
  return quantity.materialization_reason_code === "accepted_state_required";
}

/** Picker item for one catalog entry; unit is appended when the caller wants it. */
export function quantityCatalogPickerItem(
  quantity: QuantityCatalogEntry,
  label: string,
): { disabled?: boolean; label: string; value: string } {
  return quantityCatalogEntryAwaitsAcceptedState(quantity)
    ? { disabled: true, label: `${label} (after Run)`, value: quantity.id }
    : { label, value: quantity.id };
}

export function quantityCatalogEntryHasAdoptableSpatialCarrier(
  quantity: QuantityCatalogEntry,
): boolean {
  const resolved = quantity.resolved_capability;
  return Boolean(
    resolved &&
      quantityCatalogEntrySupportsAnySpatialVisualization(quantity) &&
      resolved.materialization === "materialized" &&
      resolved.carriers.some(
        (carrier) =>
          carrier.components > 0 &&
          carrier.view.length > 0 &&
          carrier.indexing !== "legacy_count_only" &&
          carrier.payload_state === "current",
      ),
  );
}

export function quantityCatalogEntrySupportsAirbox(
  quantity: QuantityCatalogEntry,
  projection?: unknown,
): boolean {
  return (
    quantityCatalogEntrySupportsSpatialVisualization(quantity, projection) &&
    quantity.domain === "full_domain"
  );
}

export function quantityCatalogSupportsQuantity(
  catalog: QuantityCatalogResource | null | undefined,
  quantityId: string,
  targetKind: "airbox" | "spatial" = "spatial",
  projection?: unknown,
): boolean | null {
  if (!catalog) return null;
  const canonicalQuantityId = storedFieldQuantityId(quantityId);
  const entry = catalog.quantities.find(
    (quantity) => resolveCanonicalQuantityId(quantity.id) === canonicalQuantityId,
  );
  if (!entry) return false;
  return targetKind === "airbox"
    ? quantityCatalogEntrySupportsAirbox(entry, projection)
    : quantityCatalogEntrySupportsSpatialVisualization(entry, projection);
}

/** Canonical catalog gate for quantities the spatial viewport may offer. */
export function fieldCatalogQuantitySupportsSpatialVisualization(
  quantity: FieldCatalogQuantity,
): boolean {
  return (
    quantity.available &&
    quantity.ui_exposed !== false &&
    quantity.spatial !== false &&
    quantity.location !== "global" &&
    quantity.kind !== "global_scalar"
  );
}

const CANONICAL_QUANTITY_IDS: Record<string, string> = {
  M: "m",
  B_drive: "B_drive",
  dm_dt: "dm_dt",
  eden_ani: "eden_ani",
  eden_demag: "eden_demag",
  eden_dmi: "eden_dmi",
  eden_drive: "eden_drive",
  eden_el: "eden_el",
  eden_kin_el: "eden_kin_el",
  eden_mel: "eden_mel",
  eden_rotated_dmi: "eden_rotated_dmi",
  eden_ex: "eden_ex",
  eden_ext: "eden_ext",
  eden_total: "eden_total",
  e_ani: "E_ani",
  e_demag: "E_demag",
  e_dmi: "E_dmi",
  e_el: "E_el",
  e_kin_el: "E_kin_el",
  e_mel: "E_mel",
  e_rotated_dmi: "E_rotated_dmi",
  e_ex: "E_ex",
  eps: "eps",
  gl_strain: "gl_strain",
  sigma: "sigma",
  pk2_stress: "pk2_stress",
  pk1_stress: "pk1_stress",
  u: "u",
  u_dot: "u_dot",
  omega_rot: "omega_rot",
  omega_lat_dot: "omega_lat_dot",
  pressure: "pressure",
  sigma_rot: "sigma_rot",
  sigma_edh: "sigma_edh",
  phi_e: "phi_e",
  piezo_phi: "phi_e",
  e_field: "e_field",
  E_field: "e_field",
  d_field: "d_field",
  D_field: "d_field",
  frozen_mask: "frozen_spins",
  frozen_spins: "frozen_spins",
  h_ani: "H_ani",
  h_ani_cubic: "H_ani_cubic",
  h_ant: "H_ant",
  h_demag: "H_demag",
  h_dmi: "H_dmi",
  h_rotated_dmi: "H_rotated_dmi",
  h_dmi_bulk: "H_dmi_bulk",
  h_drive: "H_drive",
  h_eff: "H_eff",
  h_ex: "H_ex",
  h_ext: "H_ext",
  h_mel: "H_mel",
  h_oe: "H_oe",
  h_therm: "H_therm",
  material_a: "mat_aex",
  material_aex: "mat_aex",
  material_alpha: "mat_alpha",
  material_dbulk: "mat_dbulk",
  material_dind: "mat_dind",
  material_ms: "mat_ms",
  mat_aex: "mat_aex",
  mat_alpha: "mat_alpha",
  mat_dbulk: "mat_dbulk",
  mat_dind: "mat_dind",
  mat_ms: "mat_ms",
  torque: "torque",
};

/** Transport outputs with physical support on conducting material. */
const CONDUCTOR_TRANSPORT_QUANTITIES = new Set([
  "V_electric", "J_charge", "spin_potential", "spin_current_tensor",
]);

export function isConductorTransportQuantityId(id: string): boolean {
  return CONDUCTOR_TRANSPORT_QUANTITIES.has(resolveCanonicalQuantityId(id));
}

export const DEFAULT_ELASTIC_SOLID_QUANTITY_ID = "u" as const;

export type QuantityPhysicsGroup =
  | "magnetic"
  | "magnetoelastic"
  | "mechanical"
  | "transport"
  | "other";

export const QUANTITY_PHYSICS_GROUP_ORDER: readonly QuantityPhysicsGroup[] = [
  "magnetic",
  "magnetoelastic",
  "mechanical",
  "transport",
  "other",
];

export const QUANTITY_PHYSICS_GROUP_LABELS: Record<QuantityPhysicsGroup, string> = {
  magnetic: "Magnetic",
  magnetoelastic: "Magnetoelastic",
  mechanical: "Mechanical",
  transport: "Transport",
  other: "Other",
};

export const MECHANICAL_QUANTITY_IDS = new Set([
  "u",
  "u_dot",
  "eps",
  "gl_strain",
  "sigma",
  "pk2_stress",
  "pk1_stress",
  "pressure",
  "eden_el",
  "eden_kin_el",
  "omega_rot",
  "omega_lat_dot",
  "phi_e",
  "e_field",
  "d_field",
]);

export const MAGNETOELASTIC_QUANTITY_IDS = new Set([
  "H_mel",
  "sigma_rot",
  "sigma_edh",
  "eden_mel",
]);

const TRANSPORT_QUANTITY_IDS = new Set([
  ...CONDUCTOR_TRANSPORT_QUANTITIES,
  "H_oe",
  "torque_stt",
  "torque_sot",
]);

const MAGNETIC_QUANTITY_IDS = new Set([
  "m",
  "M",
  "B",
  "B_demag",
  "B_eff",
  "B_drive",
  "H_eff",
  "H_demag",
  "H_ex",
  "H_exch",
  "H_ani",
  "H_anis",
  "H_ani_cubic",
  "H_dmi",
  "H_dmi_bulk",
  "H_rotated_dmi",
  "H_ext",
  "H_drive",
  "H_ant",
  "H_therm",
  "dm_dt",
  "torque",
  "tau",
  "Q_top",
  "frozen_spins",
  "eden_total",
  "eden_ex",
  "eden_demag",
  "eden_ani",
  "eden_dmi",
  "eden_rotated_dmi",
  "eden_ext",
  "eden_drive",
  "e_tot",
  "e_exch",
  "e_demag",
  "e_anis",
  "e_zeeman",
  "e_dmi",
  "mat_ms",
  "mat_aex",
  "mat_alpha",
  "mat_dind",
  "mat_dbulk",
  "mtj_spatial_fft",
]);

const ELASTIC_SOLID_PREFERRED_QUANTITIES = [
  "u",
  "sigma",
  "pressure",
  "eps",
  "phi_e",
  "e_field",
  "d_field",
  "gl_strain",
  "pk2_stress",
  "pk1_stress",
  "u_dot",
  "eden_el",
  "omega_rot",
  "omega_lat_dot",
  "eden_kin_el",
] as const;

export function isMechanicalQuantityId(quantityId: string): boolean {
  return MECHANICAL_QUANTITY_IDS.has(resolveCanonicalQuantityId(quantityId));
}

export function isMagnetoelasticQuantityId(quantityId: string): boolean {
  const canonical = resolveCanonicalQuantityId(quantityId);
  return MAGNETOELASTIC_QUANTITY_IDS.has(canonical);
}

export function classifyQuantityPhysicsGroup(
  quantityId: string,
  descriptor?: { readonly domain?: string | null; readonly category?: string | null } | null,
): QuantityPhysicsGroup {
  const canonical = resolveCanonicalQuantityId(quantityId);
  const domain = descriptor?.domain?.trim().toLowerCase() ?? "";
  const category = descriptor?.category?.trim().toLowerCase() ?? "";

  if (
    isMechanicalQuantityId(canonical) ||
    domain === "mechanical_domain" ||
    domain === "mechanical" ||
    category === "mechanical" ||
    category === "elasticity"
  ) {
    return "mechanical";
  }

  if (
    isMagnetoelasticQuantityId(canonical) ||
    category === "magnetoelastic"
  ) {
    return "magnetoelastic";
  }

  if (
    TRANSPORT_QUANTITY_IDS.has(canonical) ||
    category === "transport"
  ) {
    return "transport";
  }

  if (
    MAGNETIC_QUANTITY_IDS.has(canonical) ||
    domain === "magnetic_only" ||
    domain === "magnetic" ||
    category === "magnetic" ||
    isAnalysisFieldQuantityId(canonical)
  ) {
    return "magnetic";
  }

  return "other";
}

export function resolveDefaultQuantityForObjectRole(
  role: string | null | undefined,
  materialClass?: MaterialClass | null,
  availableIds?: readonly string[],
): string {
  if (isElasticSolidRole(role) || materialClass === "elastic_solid") {
    if (availableIds && availableIds.length > 0) {
      const canonicalMap = new Map<string, string>();
      for (const id of availableIds) {
        canonicalMap.set(resolveCanonicalQuantityId(id), id);
      }
      for (const preferred of ELASTIC_SOLID_PREFERRED_QUANTITIES) {
        const match = canonicalMap.get(preferred);
        if (match) return match;
      }
      const anyMechanical = availableIds.find((id) => isMechanicalQuantityId(id));
      if (anyMechanical) return anyMechanical;
    }
    return DEFAULT_ELASTIC_SOLID_QUANTITY_ID;
  }
  return "m";
}

const SCALAR_SPATIAL_QUANTITY_IDS = new Set([
  "V_electric",
  "eden_ani",
  "eden_demag",
  "eden_dmi",
  "eden_drive",
  "eden_el",
  "eden_kin_el",
  "eden_mel",
  "eden_rotated_dmi",
  "eden_ex",
  "eden_ext",
  "eden_total",
  "frozen_spins",
  "mat_ms",
  "mat_aex",
  "mat_alpha",
  "mat_dind",
  "mat_dbulk",
  "phi_e",
  "pressure",
]);

const QUANTITY_UNITS: Record<string, string> = {
  B_drive: "T",
  E_ani: "J",
  E_demag: "J",
  E_dmi: "J",
  E_el: "J",
  E_kin_el: "J",
  E_mel: "J",
  E_rotated_dmi: "J",
  E_ex: "J",
  E_ext: "J",
  E_total: "J",
  H_ani: "A/m",
  H_ani_cubic: "A/m",
  H_ant: "A/m",
  H_drive: "A/m",
  H_demag: "A/m",
  H_dmi: "A/m",
  H_rotated_dmi: "A/m",
  H_dmi_bulk: "A/m",
  H_eff: "A/m",
  H_ex: "A/m",
  H_ext: "A/m",
  H_mel: "A/m",
  H_oe: "A/m",
  H_therm: "A/m",
  J_charge: "A/m²",
  V_electric: "V",
  d_field: "C/m²",
  dm_dt: "1/s",
  e_field: "V/m",
  eden_ani: "J/m³",
  eden_demag: "J/m³",
  eden_dmi: "J/m³",
  eden_drive: "J/m³",
  eden_el: "J/m³",
  eden_kin_el: "J/m³",
  eden_mel: "J/m³",
  eden_rotated_dmi: "J/m³",
  eden_ex: "J/m³",
  eden_ext: "J/m³",
  eden_total: "J/m³",
  eps: "1",
  frozen_spins: "1",
  gl_strain: "1",
  m: "1",
  mat_aex: "J/m",
  mat_alpha: "1",
  mat_dbulk: "J/m²",
  mat_dind: "J/m²",
  mat_ms: "A/m",
  mode_hybridization_index: "1",
  mtj_conductance_s: "S",
  mtj_current_a: "A",
  mtj_joule_power_w: "W",
  mtj_resistance_ohm: "Ω",
  mtj_spatial_fft: "1",
  mtj_tmr: "1",
  mtj_voltage_v: "V",
  omega_lat_dot: "rad/s",
  omega_rot: "1",
  phi_e: "V",
  pk1_stress: "Pa",
  pk2_stress: "Pa",
  pressure: "Pa",
  sigma: "Pa",
  sigma_edh: "Pa",
  sigma_rot: "Pa",
  torque: "T",
  u: "m",
  u_dot: "m/s",
  vortex_core_local_energy_j: "J",
};

const QUANTITY_DISPLAY_NAMES: Record<string, string> = {
  B_drive: "Drive flux density",
  E_ani: "Anisotropy energy",
  E_demag: "Demagnetization energy",
  E_dmi: "DMI energy",
  E_el: "Elastic energy",
  E_ex: "Exchange energy",
  E_ext: "Zeeman energy",
  E_kin_el: "Elastic kinetic energy",
  E_mel: "Magnetoelastic energy",
  E_total: "Total energy",
  H_ani: "Anisotropy field",
  H_demag: "Demagnetizing field",
  H_dmi: "DMI field",
  H_drive: "Drive field",
  H_eff: "Effective field",
  H_ex: "Exchange field",
  H_ext: "External field",
  H_mel: "Magnetoelastic field",
  H_oe: "Oersted field",
  H_therm: "Thermal field",
  d_field: "Electric displacement D",
  dm_dt: "Magnetization rate dm/dt",
  e_field: "Electric field E",
  eden_ani: "Anisotropy energy density",
  eden_demag: "Demagnetization energy density",
  eden_dmi: "DMI energy density",
  eden_el: "Elastic energy density",
  eden_ex: "Exchange energy density",
  eden_ext: "Zeeman energy density",
  eden_kin_el: "Elastic kinetic energy density",
  eden_mel: "Magnetoelastic energy density",
  eden_total: "Total energy density",
  eps: "Strain tensor ε",
  gl_strain: "Green-Lagrange strain E_GL",
  m: "Magnetization m",
  omega_lat_dot: "Lattice angular velocity Ω_lat",
  omega_rot: "Lattice rotation ω_rot",
  phi_e: "Electric potential φ_e",
  pk1_stress: "Elastic first Piola-Kirchhoff stress P_PK1",
  pk2_stress: "Elastic second Piola-Kirchhoff stress S_PK2",
  pressure: "Hydrostatic pressure p",
  sigma: "Symmetric stress tensor σ",
  sigma_edh: "Einstein-de Haas stress σ_EdH",
  sigma_rot: "Magnetorotational stress σ_rot",
  u: "Displacement u",
  u_dot: "Mechanical velocity u_dot",
};

/**
 * Human-readable quantity name for legends and tooltips. Unknown ids fall
 * back to the id itself, so diagnostics never lose the exact identifier.
 */
export function quantityDisplayName(quantityId: string): string {
  const canonicalQuantityId = resolveCanonicalQuantityId(quantityId);
  const name = QUANTITY_DISPLAY_NAMES[canonicalQuantityId];
  return name ? `${name} (${canonicalQuantityId})` : canonicalQuantityId;
}

export const VACUUM_PERMEABILITY_H_PER_M = 4e-7 * Math.PI;

export function storedFieldQuantityId(quantityId: string): string {
  const canonicalQuantityId = resolveCanonicalQuantityId(quantityId);
  return canonicalQuantityId === "B_drive" ? "H_drive" : canonicalQuantityId;
}

export function fieldDisplayScale(quantityId: string): number {
  return resolveCanonicalQuantityId(quantityId) === "B_drive"
    ? VACUUM_PERMEABILITY_H_PER_M
    : 1;
}

export function resolveCanonicalQuantityId(quantityId: string): string {
  const trimmed = quantityId.trim();
  return CANONICAL_QUANTITY_IDS[trimmed] ?? trimmed;
}

export function normalizeQuantityIdOrDefault(
  quantityId: string | null | undefined,
  fallback = "m",
): string {
  const trimmed = quantityId?.trim() ?? "";
  return resolveCanonicalQuantityId(trimmed || fallback);
}

export function sameQuantityId(
  left: string | null | undefined,
  right: string | null | undefined,
): boolean {
  return normalizeQuantityIdOrDefault(left) === normalizeQuantityIdOrDefault(right);
}

/**
 * Analysis fields retain their artifact quantity id while using the
 * magnetization-compatible spatial carrier in the viewport data plane.
 * This must not be used as a canonical quantity alias or a catalog gate.
 */
export function sameRenderableFieldQuantityId(
  left: string | null | undefined,
  right: string | null | undefined,
): boolean {
  const leftId = normalizeQuantityIdOrDefault(left);
  const rightId = normalizeQuantityIdOrDefault(right);
  return (
    leftId === rightId ||
    (leftId === "m" && isAnalysisFieldQuantityId(rightId)) ||
    (rightId === "m" && isAnalysisFieldQuantityId(leftId))
  );
}

export function fieldCatalogQuantitySupportsAirbox(
  fieldCatalog: FieldCatalogResource | null | undefined,
  quantityId: string,
): boolean {
  const canonicalQuantityId = storedFieldQuantityId(quantityId);
  return fieldCatalog?.quantities.some(
    (quantity) =>
      quantity.domain === "full_domain" &&
      storedFieldQuantityId(quantity.quantity_id) === canonicalQuantityId,
  ) ?? false;
}

export function isScalarSpatialQuantityId(quantityId: string): boolean {
  return SCALAR_SPATIAL_QUANTITY_IDS.has(resolveCanonicalQuantityId(quantityId));
}

export function isAnalysisFieldQuantityId(quantityId: string): boolean {
  const canonicalQuantityId = resolveCanonicalQuantityId(quantityId);
  return (
    canonicalQuantityId === "mtj_spatial_fft" ||
    canonicalQuantityId.startsWith("analysis:frequency-response:") ||
    canonicalQuantityId.startsWith("analysis:eigen:")
  );
}

export function quantityUnitForColorbar(quantityId: string): string {
  return QUANTITY_UNITS[resolveCanonicalQuantityId(quantityId)] ?? "";
}
