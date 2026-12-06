import { describe, expect, it } from "vitest";

import { quantitySymbolParts } from "@/modules/field-map/model/planarQuantitySymbol";

import type { QuantityCatalogResource } from "./apiTypes";
import {
  classifyQuantityPhysicsGroup,
  DEFAULT_ELASTIC_SOLID_QUANTITY_ID,
  isMagnetoelasticQuantityId,
  isMechanicalQuantityId,
  isScalarSpatialQuantityId,
  quantityCatalogEntryHasAdoptableSpatialCarrier,
  quantityCatalogEntrySupportsAirbox,
  quantityCatalogEntrySupportsSpatialVisualization,
  quantityDisplayName,
  quantityUnitForColorbar,
  resolveCanonicalQuantityId,
  resolveDefaultQuantityForObjectRole,
} from "./quantityIds";

describe("quantity catalog visualization selector", () => {
  it("normalizes rotated DMI IDs and exposes canonical SI units", () => {
    expect(resolveCanonicalQuantityId("h_rotated_dmi")).toBe("H_rotated_dmi");
    expect(resolveCanonicalQuantityId("e_rotated_dmi")).toBe("E_rotated_dmi");
    expect(resolveCanonicalQuantityId("eden_rotated_dmi")).toBe("eden_rotated_dmi");
    expect(quantityUnitForColorbar("H_rotated_dmi")).toBe("A/m");
    expect(quantityUnitForColorbar("E_rotated_dmi")).toBe("J");
    expect(quantityUnitForColorbar("eden_rotated_dmi")).toBe("J/m³");
    expect(isScalarSpatialQuantityId("eden_rotated_dmi")).toBe(true);
  });

  it("treats the resolved Frozen Spins mask as a canonical scalar viewport quantity", () => {
    expect(resolveCanonicalQuantityId("frozen_spins")).toBe("frozen_spins");
    expect(resolveCanonicalQuantityId("frozen_mask")).toBe("frozen_spins");
    expect(isScalarSpatialQuantityId("frozen_spins")).toBe(true);
    expect(quantityUnitForColorbar("frozen_spins")).toBe("1");

    const quantity = {
      id: "frozen_spins",
      domain: "magnetic_only",
      interactive_preview: true,
      location: "node",
      materializable: true,
      renderable: true,
      requestable: true,
      solver_capability: "supported",
      supports_preview_3d: true,
      resolved_capability: {
        provider: "available",
        request: "field_vector",
        materialization: "materialized",
        render: "renderable",
        publication: "interactive",
        scope: "magnetic_only",
        reason_code: null,
        lane: "fdm_cpu_reference",
        precision: "double",
        carriers: [
          {
            carrier_id: "fdm:resolved-grid:full",
            scope: "full",
            scope_kind: "full",
            components: 1,
            indexing: "cell",
            view: "full",
            payload_state: "current",
          },
        ],
      },
    } as unknown as QuantityCatalogResource["quantities"][number];

    expect(quantityCatalogEntrySupportsSpatialVisualization(quantity)).toBe(true);
    expect(quantityCatalogEntryHasAdoptableSpatialCarrier(quantity)).toBe(true);
    expect(quantityCatalogEntrySupportsAirbox(quantity)).toBe(false);
  });

  it("separates requestable quantities from adoptable carrier evidence", () => {
    const quantity = {
      id: "H_demag",
      interactive_preview: true,
      location: "node",
      materializable: true,
      renderable: true,
      requestable: true,
      solver_capability: "supported",
      supports_preview_3d: true,
      resolved_capability: {
        provider: "available",
        request: "field_vector",
        materialization: "unmaterialized",
        render: "renderable",
        publication: "interactive",
        scope: "full_domain",
        reason_code: "field_unmaterialized",
        lane: "fem_cpu_native",
        precision: "double",
        carriers: [],
      },
    } as unknown as QuantityCatalogResource["quantities"][number];

    expect(quantityCatalogEntrySupportsSpatialVisualization(quantity)).toBe(true);
    expect(quantityCatalogEntryHasAdoptableSpatialCarrier(quantity)).toBe(false);

    const materialized = {
      ...quantity,
      resolved_capability: {
        ...quantity.resolved_capability!,
        materialization: "materialized",
        reason_code: null,
        carriers: [
          {
            carrier_id: "fdm:verified-grid:full",
            scope: "full",
            scope_kind: "full",
            components: 3,
            indexing: "cell",
            view: "full",
            payload_state: "current",
          },
        ],
      },
    } as QuantityCatalogResource["quantities"][number];
    expect(quantityCatalogEntryHasAdoptableSpatialCarrier(materialized)).toBe(true);
  });

  it("uses resolved carrier metadata and rejects legacy-unverified payloads", () => {
    const quantity = {
      id: "H_demag",
      interactive_preview: true,
      location: "node",
      materializable: true,
      renderable: true,
      requestable: true,
      solver_capability: "supported",
      supports_preview_3d: true,
      resolved_capability: {
        provider: "available",
        request: "field_vector",
        materialization: "legacy_unverified",
        render: "renderable",
        publication: "interactive",
        scope: "full_domain",
        reason_code: "legacy_unverified",
        lane: "fem_cpu_native",
        precision: "double",
        carriers: [
          {
            carrier_id: "legacy:H_demag",
            scope: "full_domain",
            components: 3,
            indexing: "legacy_count_only",
            view: "full",
            payload_version: "fmvp.v2",
            payload_state: "legacy_unverified",
          },
        ],
      },
    } as QuantityCatalogResource["quantities"][number];

    expect(quantityCatalogEntrySupportsSpatialVisualization(quantity)).toBe(false);
    expect(quantityCatalogEntryHasAdoptableSpatialCarrier(quantity)).toBe(false);
  });

  it("keeps a requestable full-domain quantity selectable after a materialization error", () => {
    const quantity = {
      domain: "full_domain",
      id: "H_demag",
      resolved_capability: {
        provider: "available",
        request: "field_vector",
        materialization: "unavailable",
        render: "renderable",
        publication: "interactive",
        scope: "full_domain",
        reason_code: "field_materialization_error",
        lane: "fdm_cuda",
        precision: "double",
        carriers: [],
      },
    } as unknown as QuantityCatalogResource["quantities"][number];

    expect(quantityCatalogEntrySupportsSpatialVisualization(quantity)).toBe(true);
    expect(quantityCatalogEntrySupportsAirbox(quantity)).toBe(true);
    expect(quantityCatalogEntryHasAdoptableSpatialCarrier(quantity)).toBe(false);
  });

  it("accepts prepared_initial_state magnetization with true resolved lane without requiring unresolved", () => {
    const basePreparedM = {
      id: "m",
      domain: "magnetic_only",
      shape: "vector_field",
      location: "node",
      n_comp: 3,
      capability_state: "unsupported",
      solver_capability: "unsupported",
      requestable: true,
      materializable: false,
      renderable: true,
      interactive_preview: true,
      supports_preview_3d: true,
      publication_state: "interactive",
      resolved_capability: {
        quantity_id: "m",
        provider: "unavailable",
        reason_code: "prepared_initial_state",
        lane: "fdm_cpu_reference",
        scope: "magnetic_only",
        request: "field_vector",
        materialization: "materialized",
        render: "renderable",
        publication: "interactive",
        precision: "double",
        carriers: [
          {
            carrier_id: "prepared:m:full",
            carrier_fingerprint: "fp-1",
            components: 3,
            indexing: "node",
            scope: "full",
            scope_kind: "full",
            view: "3D",
            payload_state: "current",
          },
        ],
      },
    } as unknown as QuantityCatalogResource["quantities"][number];

    expect(quantityCatalogEntrySupportsSpatialVisualization(basePreparedM)).toBe(true);
    expect(
      quantityCatalogEntrySupportsSpatialVisualization({
        ...basePreparedM,
        resolved_capability: {
          ...basePreparedM.resolved_capability!,
          lane: "fem_cpu_native",
        },
      }),
    ).toBe(true);
    expect(
      quantityCatalogEntrySupportsSpatialVisualization({
        ...basePreparedM,
        resolved_capability: {
          ...basePreparedM.resolved_capability!,
          lane: "unresolved",
        },
      }),
    ).toBe(true);
    expect(
      quantityCatalogEntrySupportsSpatialVisualization({
        ...basePreparedM,
        resolved_capability: {
          ...basePreparedM.resolved_capability!,
          lane: "",
        },
      }),
    ).toBe(false);
  });

  it("classifies physics groups and resolves role/class default visualization quantities", () => {
    expect(DEFAULT_ELASTIC_SOLID_QUANTITY_ID).toBe("u");
    expect(isMechanicalQuantityId("u")).toBe(true);
    expect(isMechanicalQuantityId("sigma")).toBe(true);
    expect(isMechanicalQuantityId("eden_el")).toBe(true);
    expect(isMechanicalQuantityId("m")).toBe(false);

    expect(isMagnetoelasticQuantityId("H_mel")).toBe(true);
    expect(isMagnetoelasticQuantityId("h_mel")).toBe(true);
    expect(isMagnetoelasticQuantityId("eden_mel")).toBe(true);
    expect(isMagnetoelasticQuantityId("u")).toBe(false);

    expect(classifyQuantityPhysicsGroup("m")).toBe("magnetic");
    expect(classifyQuantityPhysicsGroup("H_mel")).toBe("magnetoelastic");
    expect(classifyQuantityPhysicsGroup("H_rotated_dmi")).toBe("magnetic");
    expect(classifyQuantityPhysicsGroup("eden_rotated_dmi")).toBe("magnetic");
    expect(classifyQuantityPhysicsGroup("u")).toBe("mechanical");
    expect(classifyQuantityPhysicsGroup("custom_mech", { domain: "mechanical_domain" })).toBe(
      "mechanical",
    );
    expect(classifyQuantityPhysicsGroup("J_charge")).toBe("transport");
    expect(classifyQuantityPhysicsGroup("custom_unknown")).toBe("other");

    expect(resolveDefaultQuantityForObjectRole("solid")).toBe("u");
    expect(resolveDefaultQuantityForObjectRole("solid", null, ["m", "sigma", "eps"])).toBe("sigma");
    expect(resolveDefaultQuantityForObjectRole("magnetic", "elastic_solid")).toBe("u");
    expect(resolveDefaultQuantityForObjectRole("magnetic", "magnetoelastic")).toBe("m");
    expect(resolveDefaultQuantityForObjectRole("magnetic", "ferromagnet")).toBe("m");
  });

  it("registers Magnetoelastic v2.1 quantities (pressure, omega_lat_dot, sigma_edh) with exact units, shapes, labels, and groups", () => {
    expect(resolveCanonicalQuantityId("pressure")).toBe("pressure");
    expect(isMechanicalQuantityId("pressure")).toBe(true);
    expect(isMagnetoelasticQuantityId("pressure")).toBe(false);
    expect(classifyQuantityPhysicsGroup("pressure")).toBe("mechanical");
    expect(isScalarSpatialQuantityId("pressure")).toBe(true);
    expect(quantityUnitForColorbar("pressure")).toBe("Pa");
    expect(quantityDisplayName("pressure")).toContain("pressure");

    expect(resolveCanonicalQuantityId("omega_lat_dot")).toBe("omega_lat_dot");
    expect(isMechanicalQuantityId("omega_lat_dot")).toBe(true);
    expect(isMagnetoelasticQuantityId("omega_lat_dot")).toBe(false);
    expect(classifyQuantityPhysicsGroup("omega_lat_dot")).toBe("mechanical");
    expect(isScalarSpatialQuantityId("omega_lat_dot")).toBe(false);
    expect(quantityUnitForColorbar("omega_lat_dot")).toBe("rad/s");
    expect(quantityDisplayName("omega_lat_dot")).toContain("Ω_lat");

    expect(resolveCanonicalQuantityId("sigma_edh")).toBe("sigma_edh");
    expect(isMagnetoelasticQuantityId("sigma_edh")).toBe(true);
    expect(isMechanicalQuantityId("sigma_edh")).toBe(false);
    expect(classifyQuantityPhysicsGroup("sigma_edh")).toBe("magnetoelastic");
    expect(isScalarSpatialQuantityId("sigma_edh")).toBe(false);
    expect(quantityUnitForColorbar("sigma_edh")).toBe("Pa");
    expect(quantityDisplayName("sigma_edh")).toContain("σ_EdH");

    expect(resolveDefaultQuantityForObjectRole("solid", "elastic_solid", ["m", "pressure"])).toBe(
      "pressure",
    );
  });

  it("registers Magnetoelastic v2.2 piezoelectric and finite-strain quantities with exact aliases, units, shapes, groups, and symbols", () => {
    expect(resolveCanonicalQuantityId("phi_e")).toBe("phi_e");
    expect(resolveCanonicalQuantityId("piezo_phi")).toBe("phi_e");
    expect(isMechanicalQuantityId("piezo_phi")).toBe(true);
    expect(classifyQuantityPhysicsGroup("piezo_phi")).toBe("mechanical");
    expect(isScalarSpatialQuantityId("phi_e")).toBe(true);
    expect(isScalarSpatialQuantityId("piezo_phi")).toBe(true);
    expect(quantityUnitForColorbar("piezo_phi")).toBe("V");
    expect(quantityDisplayName("phi_e")).toContain("φ_e");
    expect(quantitySymbolParts("piezo_phi")).toEqual({ base: "φ", sub: "e" });

    expect(resolveCanonicalQuantityId("e_field")).toBe("e_field");
    expect(resolveCanonicalQuantityId("E_field")).toBe("e_field");
    expect(isMechanicalQuantityId("E_field")).toBe(true);
    expect(isScalarSpatialQuantityId("e_field")).toBe(false);
    expect(quantityUnitForColorbar("E_field")).toBe("V/m");
    expect(quantitySymbolParts("E_field")).toEqual({ base: "E" });

    expect(resolveCanonicalQuantityId("d_field")).toBe("d_field");
    expect(resolveCanonicalQuantityId("D_field")).toBe("d_field");
    expect(isMechanicalQuantityId("D_field")).toBe(true);
    expect(isScalarSpatialQuantityId("d_field")).toBe(false);
    expect(quantityUnitForColorbar("D_field")).toBe("C/m²");
    expect(quantitySymbolParts("D_field")).toEqual({ base: "D" });

    expect(resolveCanonicalQuantityId("gl_strain")).toBe("gl_strain");
    expect(isMechanicalQuantityId("gl_strain")).toBe(true);
    expect(isScalarSpatialQuantityId("gl_strain")).toBe(false);
    expect(quantityUnitForColorbar("gl_strain")).toBe("1");
    expect(quantitySymbolParts("gl_strain")).toEqual({ base: "E", sub: "GL" });

    expect(resolveCanonicalQuantityId("pk2_stress")).toBe("pk2_stress");
    expect(isMechanicalQuantityId("pk2_stress")).toBe(true);
    expect(isScalarSpatialQuantityId("pk2_stress")).toBe(false);
    expect(quantityUnitForColorbar("pk2_stress")).toBe("Pa");
    expect(quantitySymbolParts("pk2_stress")).toEqual({ base: "S", sub: "PK2" });

    expect(resolveCanonicalQuantityId("pk1_stress")).toBe("pk1_stress");
    expect(isMechanicalQuantityId("pk1_stress")).toBe(true);
    expect(isScalarSpatialQuantityId("pk1_stress")).toBe(false);
    expect(quantityUnitForColorbar("pk1_stress")).toBe("Pa");
    expect(quantitySymbolParts("pk1_stress")).toEqual({ base: "P", sub: "PK1" });
  });
});
