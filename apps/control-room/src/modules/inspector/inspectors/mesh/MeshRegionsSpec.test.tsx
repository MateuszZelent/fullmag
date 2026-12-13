import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { MeshRegionsInspectorSpecPanel } from "./MeshRegionsSpec";

const mockSceneData = {
  revision: 4,
  objects: [
    {
      id: "slab",
      name: "Mini Slab",
      regions: [
        {
          region_id: "inner_core",
          name: "Inner Core",
          realization_policy: "conformal",
        },
      ],
    },
  ],
};

const mockManifestData = {
  mesh_parts: [
    {
      part_id: "part-slab",
      label: "slab",
      owner_object_id: "slab",
      element_count: 944,
    },
    {
      part_id: "part-core",
      label: "inner_core",
      owner_object_id: "slab",
      region_id: "inner_core",
      element_count: 320,
    },
  ],
  regions: [],
};

vi.mock("@/kernel/KernelContext", () => ({
  useKernel: () => ({
    selection: { set: vi.fn() },
    visualization: { patchTarget: vi.fn(), clearTarget: vi.fn() },
  }),
}));

vi.mock("@/kernel/resources/geometryLifecycleResources", () => ({
  useSceneResource: () => ({ data: mockSceneData, status: "ready", error: null }),
  useMeshSharedDomainManifestResource: () => ({
    data: mockManifestData,
    status: "ready",
    error: null,
  }),
  useMeshSemanticsResource: () => ({ data: null, status: "idle", error: null }),
  useMeshBuildCurrent: () => ({ data: null, status: "idle", error: null }),
  useMeshBuildLatestSuccessful: () => ({ data: null, status: "idle", error: null }),
}));

vi.mock("@/modules/inspector/shared", () => ({
  SpecInspectorHost: ({
    spec,
  }: {
    spec: {
      sections: Array<{
        id: string;
        rows: Array<{
          type: string;
          rows?: () => Array<{
            id: string;
            label: string;
            kindLabel: string;
            elementsText: string;
            jumpSelection?: { nodeId?: string } | null;
          }>;
        }>;
      }>;
    };
  }) => {
    const hierarchySection = spec.sections.find((s) => s.id === "region-hierarchy-section");
    const tableRow = hierarchySection?.rows.find((r) => r.type === "table");
    const items = tableRow?.rows?.() ?? [];
    return (
      <div data-testid="mesh-regions-host">
        {items.map((item) => (
          <div key={item.id} data-jump-node={item.jumpSelection?.nodeId ?? ""}>
            {item.label}|{item.kindLabel}|{item.elementsText}
          </div>
        ))}
      </div>
    );
  },
}));

describe("MeshRegionsInspectorSpecPanel", () => {
  it("renders authored regions keyed by region_id under their owner object", () => {
    const html = renderToStaticMarkup(
      <MeshRegionsInspectorSpecPanel
        selection={{
          kind: "mesh.regions",
          label: "Regions & Parts",
          nodeId: "model:mesh:regions",
          objectId: null,
          ref: null,
        }}
      />,
    );

    expect(html).toContain("Mini Slab|Object|1,264");
    expect(html).toContain("Inner Core|Region|320");
    expect(html).toContain("model:object:slab:region:inner_core:mesh");
  });
});
