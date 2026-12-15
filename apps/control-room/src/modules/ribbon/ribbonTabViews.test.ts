import { describe, expect, it } from "vitest";

import type {
  FieldCatalogResource,
  QuantityCatalogResource,
} from "@/kernel/api/apiTypes";

import { surfaceFieldStatus } from "./ribbonContributions";
import { quantityItemsForVisualizationTarget } from "./ribbonTabViews";

describe("quantityItemsForVisualizationTarget", () => {
  it("shows only the active disabled loading item before catalogs arrive", () => {
    expect(quantityItemsForVisualizationTarget("H_demag", "object")).toEqual([
      {
        disabled: true,
        label: "Loading quantity catalog / H_demag",
        value: "H_demag",
      },
    ]);
  });

  it("lists plan quantities that need an accepted run as disabled, not hidden", () => {
    const entry = (id: string, label: string, overrides: object) => ({
      capability_state: "supported",
      solver_capability: "supported",
      requestable: true,
      renderable: true,
      publication_state: "interactive",
      description: label,
      domain: "magnetic_only",
      id,
      interactive_preview: true,
      label,
      location: "cell",
      n_comp: 3,
      normalization_hint: "max_abs",
      shape: "vector_field",
      supports_export: true,
      supports_history: false,
      supports_preview_2d: true,
      supports_preview_3d: true,
      unit: "",
      resolved_capability: {
        quantity_id: id,
        provider: "available",
        request: "field_vector",
        render: "renderable",
        publication: "interactive",
        scope: "magnetic_only",
        lane: "fdm_cpu_reference",
        precision: "double",
        carriers: [],
      },
      ...overrides,
    });
    const quantityCatalog = {
      schema_version: "v1",
      quantities: [
        entry("m", "Magnetization", {
          materializable: true,
          materialization_state: "complete",
        }),
        entry("H_ex", "Exchange Field", {
          materializable: false,
          materialization_state: "unmaterialized",
          materialization_reason_code: "accepted_state_required",
        }),
      ],
    } as unknown as QuantityCatalogResource;

    expect(
      quantityItemsForVisualizationTarget("m", "object", null, quantityCatalog),
    ).toEqual([
      { label: "Magnetization", value: "m" },
      { disabled: true, label: "Exchange Field (after Run)", value: "H_ex" },
    ]);
  });

  it("offers advertised materializable quantities before field payloads exist", () => {
    const fieldCatalog = {
      domain_generation_id: "fdm-generation-1",
      quantities: [],
      revision: 3,
    } as FieldCatalogResource;
    const quantityCatalog = {
      schema_version: "v1",
      quantities: [
        {
          capability_state: "supported",
          solver_capability: "supported",
          requestable: true,
          renderable: true,
          publication_state: "published",
          description: "Demagnetization field",
          domain: "full_domain",
          id: "H_demag",
          interactive_preview: true,
          label: "Demag field",
          location: "node",
          materializable: true,
          materialization_state: "unmaterialized",
          n_comp: 3,
          normalization_hint: "max_abs",
          shape: "vector_field",
          supports_export: true,
          supports_history: false,
          supports_preview_2d: true,
          supports_preview_3d: true,
          unit: "A/m",
        },
        {
          capability_state: "supported",
          solver_capability: "supported",
          requestable: true,
          renderable: true,
          publication_state: "published",
          description: "Demag energy density",
          domain: "magnetic_only",
          id: "eden_demag",
          interactive_preview: true,
          label: "Demag energy density",
          location: "cell",
          materializable: true,
          materialization_state: "unmaterialized",
          n_comp: 1,
          normalization_hint: "signed",
          shape: "spatial_scalar",
          supports_export: true,
          supports_history: false,
          supports_preview_2d: true,
          supports_preview_3d: true,
          unit: "J/m³",
        },
      ],
    } as QuantityCatalogResource;

    expect(
      quantityItemsForVisualizationTarget(
        "H_demag",
        "airbox",
        fieldCatalog,
        quantityCatalog,
      ).map((item) => item.value),
    ).toEqual(["H_demag"]);
    expect(
      quantityItemsForVisualizationTarget(
        "eden_demag",
        "object",
        fieldCatalog,
        quantityCatalog,
      ).map((item) => item.value),
    ).toEqual(["H_demag", "eden_demag"]);
  });

  it("offers a resolved Frozen Spins mask as a standard object quantity", () => {
    const fieldCatalog = {
      domain_generation_id: "fdm-generation-1",
      quantities: [],
      revision: 4,
    } as FieldCatalogResource;
    const quantityCatalog = {
      schema_version: "v1",
      quantities: [
        {
          capability_state: "supported",
          description: "Resolved Frozen Spins mask",
          domain: "magnetic_only",
          id: "frozen_spins",
          interactive_preview: true,
          label: "Frozen Spins",
          location: "node",
          materializable: true,
          materialization_state: "unmaterialized",
          n_comp: 1,
          normalization_hint: "none",
          publication_state: "published",
          renderable: true,
          requestable: true,
          resolved_capability: {
            carriers: [],
            lane: "fdm_cpu_reference",
            materialization: "unmaterialized",
            precision: "double",
            provider: "available",
            publication: "interactive",
            reason_code: "field_unmaterialized",
            render: "renderable",
            request: "field_vector",
            scope: "magnetic_only",
          },
          shape: "spatial_scalar",
          solver_capability: "supported",
          supports_export: true,
          supports_history: false,
          supports_preview_2d: true,
          supports_preview_3d: true,
          unit: "1",
        },
      ],
    } as unknown as QuantityCatalogResource;

    expect(
      quantityItemsForVisualizationTarget(
        "m",
        "object",
        fieldCatalog,
        quantityCatalog,
      ),
    ).toEqual([
      { disabled: true, label: "Unavailable / m", value: "m" },
      { label: "Frozen Spins / 1", value: "frozen_spins" },
    ]);
    expect(
      quantityItemsForVisualizationTarget(
        "H_demag",
        "airbox",
        fieldCatalog,
        quantityCatalog,
      ),
    ).toEqual([]);
  });

  it("offers only catalog full-domain quantities for an Airbox", () => {
    const fieldCatalog = {
      domain_generation_id: "fdm-generation-1",
      quantities: [
        { available: true, domain: "full_domain", quantity_id: "H_demag" },
        { available: true, domain: "full_domain", quantity_id: "H_ant" },
        { available: false, domain: "full_domain", quantity_id: "H_eff" },
        { available: true, domain: "magnetic_only", quantity_id: "m" },
        { available: true, domain: "magnetic_only", quantity_id: "H_ex" },
      ],
      revision: 3,
    } as FieldCatalogResource;

    expect(
      quantityItemsForVisualizationTarget("H_demag", "airbox", fieldCatalog).map(
        (item) => item.value,
      ),
    ).toEqual(["H_demag", "H_ant"]);
    expect(
      quantityItemsForVisualizationTarget("H_eff", "airbox", fieldCatalog),
    ).toEqual([
      { label: "H_demag", value: "H_demag" },
      { label: "H_ant", value: "H_ant" },
    ]);
    expect(quantityItemsForVisualizationTarget("H_demag", "airbox")).toEqual([
      {
        disabled: true,
        label: "Loading quantity catalog / H_demag",
        value: "H_demag",
      },
    ]);
  });

  it("does not preserve an incompatible active magnetization item in the Airbox list", () => {
    const fieldCatalog = {
      domain_generation_id: "fdm-generation-1",
      quantities: [
        { available: true, domain: "magnetic_only", quantity_id: "m" },
        { available: true, domain: "full_domain", quantity_id: "H_demag" },
      ],
      revision: 3,
    } as FieldCatalogResource;

    expect(
      quantityItemsForVisualizationTarget("m", "airbox", fieldCatalog),
    ).toEqual([{ label: "H_demag", value: "H_demag" }]);
  });

  it("uses every available spatial catalog quantity for objects, and only full-domain ones for an Airbox", () => {
    const fieldCatalog = {
      domain_generation_id: "fdm-generation-1",
      quantities: [
        { available: true, ui_exposed: true, kind: "vector_field", location: "node", domain: "magnetic_only", quantity_id: "m", label: "Magnetization", unit: "1" },
        { available: true, ui_exposed: true, kind: "vector_field", location: "node", domain: "full_domain", quantity_id: "H_eff", label: "Effective field", unit: "A/m" },
        { available: true, ui_exposed: true, kind: "vector_field", location: "node", domain: "full_domain", quantity_id: "H_demag", label: "Demag field", unit: "A/m" },
        { available: true, ui_exposed: true, kind: "vector_field", location: "node", domain: "full_domain", quantity_id: "H_ext", label: "External field", unit: "A/m" },
        { available: true, ui_exposed: true, kind: "vector_field", location: "node", domain: "full_domain", quantity_id: "H_oe", label: "Oersted field", unit: "A/m" },
        { available: true, ui_exposed: true, kind: "vector_field", location: "node", domain: "magnetic_only", quantity_id: "H_dmi", label: "DMI field", unit: "A/m" },
        { available: true, ui_exposed: true, kind: "spatial_scalar", location: "cell", domain: "magnetic_only", quantity_id: "eden_demag", label: "Demag energy density", unit: "J/m³" },
        { available: false, ui_exposed: true, kind: "vector_field", location: "node", domain: "full_domain", quantity_id: "H_therm", label: "Thermal field", unit: "A/m" },
        { available: true, ui_exposed: false, kind: "spatial_scalar", location: "node", domain: "full_domain", quantity_id: "phi", label: "Demag potential", unit: "A" },
        { available: true, ui_exposed: true, kind: "global_scalar", location: "global", domain: "magnetic_only", quantity_id: "E_total", label: "Total energy", unit: "J" },
      ],
      revision: 3,
    } as FieldCatalogResource;

    expect(
      quantityItemsForVisualizationTarget("H_eff", "object", fieldCatalog).map(
        (item) => item.value,
      ),
    ).toEqual(["m", "H_eff", "H_demag", "H_ext", "H_oe", "H_dmi", "eden_demag"]);
    expect(
      quantityItemsForVisualizationTarget("H_eff", "airbox", fieldCatalog).map(
        (item) => item.value,
      ),
    ).toEqual(["H_eff", "H_demag", "H_ext", "H_oe"]);
    expect(
      quantityItemsForVisualizationTarget("H_therm", "object", fieldCatalog)[0],
    ).toEqual({ disabled: true, label: "Unavailable / H_therm", value: "H_therm" });
  });

  it("reports Field status none when field catalog has no available spatial quantities even with positive field_revision, and never reports unknown (H8)", () => {
    const staleRevStatus = {
      resources: { field_revision: 137, fields_revision: 137 },
    } as never;

    expect(
      surfaceFieldStatus("orientation", staleRevStatus, {
        quantities: [],
        revision: 137,
      } as unknown as FieldCatalogResource),
    ).toEqual({ tone: "warning", value: "none" });

    expect(
      surfaceFieldStatus("orientation", staleRevStatus, {
        quantities: [
          { available: false, quantity_id: "m" },
          { available: true, kind: "global_scalar", location: "global", quantity_id: "E_total" },
          {
            available: true,
            kind: "spatial_scalar",
            location: "cell",
            quantity_id: "mat_alpha",
            reason_code: "prepared_damping_read_only",
            spatial: true,
          },
        ],
        revision: 137,
      } as unknown as FieldCatalogResource),
    ).toEqual({ tone: "warning", value: "none" });

    expect(
      surfaceFieldStatus("orientation", staleRevStatus, {
        quantities: [{ available: true, kind: "vector_field", location: "node", quantity_id: "m" }],
        revision: 137,
      } as unknown as FieldCatalogResource),
    ).toEqual({ tone: "success", value: "available r137" });

    const loadingStatus = surfaceFieldStatus("orientation", null, null);
    expect(loadingStatus.value).toBe("loading");
    expect(loadingStatus.value.toLowerCase()).not.toContain("unknown");
  });
});
