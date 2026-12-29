import { readFileSync } from "node:fs";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { MeshSizeFieldsInspectorSpecPanel } from "./MeshSizeFieldSpec";

const mocks = vi.hoisted(() => ({
  sizeFieldsData: {
    revision: 5,
    realized_size_fields: {
      fields: [
        {
          id: "sf-1",
          kind: "ComponentRestrictedGradedBox",
          source: "region_mesh_policy",
          status: "applied",
          params: {
            VIn: 2.6e-9,
            VOut: 18e-9,
            Thickness: 12e-9,
            XMin: -40e-9,
            XMax: 40e-9,
          },
        },
        {
          id: "sf-2",
          kind: "Box",
          source: "object:bottom-fm",
          owner_object_id: "bottom-fm",
          status: "applied",
          params: {
            VIn: 3e-9,
            VOut: 15e-9,
          },
        },
      ],
    },
  } as Record<string, unknown>,
}));

vi.mock("@/kernel/resources/useSessionStatus", () => ({
  useSessionStatusSelector: (select: (status: { data: { resources: { mesh_revision: number } } }) => unknown) =>
    select({ data: { resources: { mesh_revision: 5 } } }),
}));

vi.mock("@/kernel/resources/geometryLifecycleResources", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@/kernel/resources/geometryLifecycleResources")>();
  return {
    ...actual,
    useMeshSharedDomainRealizedSizeFieldsResource: () => ({
      data: mocks.sizeFieldsData,
      status: "ready",
      error: null,
    }),
    useMeshBuildCurrent: () => ({
      data: { shared_domain_build_report: { thin_film_diagnostics: [] } },
      status: "ready",
      error: null,
    }),
  };
});

vi.mock("@/modules/inspector/shared", () => ({
  SpecInspectorHost: ({
    spec,
    baseline,
  }: {
    spec: {
      sections: Array<{
        id: string;
        rows: Array<{ type: string; render?: (ctx: { draft: unknown; selectNode: () => void }) => unknown }>;
      }>;
    };
    baseline: unknown;
  }) => {
    const tableSection = spec.sections.find((s) => s.id === "fields-table");
    const customRow = tableSection?.rows.find((r) => r.type === "custom");
    return (
      <div data-slot="size-fields-host">
        {customRow?.render?.({ draft: baseline, selectNode: vi.fn() }) as never}
      </div>
    );
  },
}));

describe("MeshSizeFieldsInspectorSpecPanel & narrow responsive CSS (MO-9a, MO-10)", () => {
  it("renders a keyboard-scrollable stackable table showing full parameters and object edit action (MO-9a)", () => {
    const html = renderToStaticMarkup(
      <MeshSizeFieldsInspectorSpecPanel
        selection={{
          kind: "mesh.size-fields",
          label: "Realized Size Fields",
          nodeId: "model:mesh:size-fields",
          objectId: null,
          ref: null,
        }}
      />,
    );

    expect(html).toContain('role="region"');
    expect(html).toContain('tabindex="0"');
    expect(html).toContain("fm-inspector-table__el--stackable");
    expect(html).toContain("ComponentRestrictedGradedBox");
    expect(html).toContain("region_mesh_policy");
    expect(html).toContain("Applied");
    expect(html).toContain("Edit policy");
    expect(html.toLowerCase()).not.toContain("unknown");
  });

  it("enforces container-query table stacking in inspector.css and non-midword ribbon labels in ribbon.css (MO-9a, MO-10)", () => {
    const inspectorCss = readFileSync(
      new URL("../../../../design/styles/inspector.css", import.meta.url),
      "utf8",
    );
    expect(inspectorCss).toMatch(
      /\.fm-inspector-table__wrap\s*\{[^}]*max-inline-size:\s*100%[^}]*container-type:\s*inline-size/s,
    );
    expect(inspectorCss).toContain("@container (width < 30rem)");

    const ribbonCss = readFileSync(
      new URL("../../../../design/styles/ribbon.css", import.meta.url),
      "utf8",
    );
    expect(ribbonCss).toMatch(/--fm-ribbon-action-width:\s*(?:7[4-9]|[89]\d)px/);
    expect(ribbonCss).toMatch(
      /\.fm-ribbon-action__label\s*\{[^}]*overflow-wrap:\s*normal[^}]*word-break:\s*normal/s,
    );
  });
});
