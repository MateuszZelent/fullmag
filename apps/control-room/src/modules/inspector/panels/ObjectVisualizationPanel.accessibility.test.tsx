import { renderToStaticMarkup } from "react-dom/server";
import { femMeshReadinessLabel } from "./ObjectVisualizationPanelModel";
import { describe, expect, it, vi } from "vitest";

import {
  ColorField,
  VisualizationRadioGroup,
  VisualizationToggleButton,
} from "./ObjectVisualizationPanel";
import {
  NumberField,
  VisualizationDisplayPassesSection,
  VisualizationWireframeGeometryScopeSection,
  VisualizationOverridesSection,
  VisualizationRenderModeSection,
} from "./ObjectVisualizationTargetSection";
import {
  AIRBOX_VISUALIZATION_TARGET,
  DEFAULT_AIRBOX_VISUALIZATION,
  DEFAULT_OBJECT_VISUALIZATION,
  DEFAULT_FDM_UNIVERSE_OUTSIDE_SUPPORT_VISUALIZATION,
  FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET,
  resolveEffectiveVisualizationSettings,
} from "@/kernel/visualization/ObjectVisualizationController";
import {
  nextVisualizationRadioValue,
  visualizationSectionDisabledDescription,
} from "./ObjectVisualizationPanelAccessibility";

describe("ObjectVisualizationPanel accessibility controls", () => {
  it("distinguishes a settled empty FEM manifest from an in-flight request after CAD import", () => {
    expect(femMeshReadinessLabel("ready", false, 1)).toBe("Not published");
    expect(femMeshReadinessLabel("idle", false, 1)).toBe("Not published");
    expect(femMeshReadinessLabel("loading", false, 1)).toBe("Loading");
    expect(femMeshReadinessLabel("ready", true, 1)).toBe("Ready");
    expect(femMeshReadinessLabel("error", false, 1)).toBe("Unavailable");
  });

  it("renders one Airbox master control without duplicate geometry toggles", () => {
    const html = renderToStaticMarkup(
      <VisualizationDisplayPassesSection
        displaySettings={DEFAULT_AIRBOX_VISUALIZATION}
        passControlsDisabled
        patch={vi.fn().mockResolvedValue(undefined)}
        isFieldPending={() => false}
        primitiveDisplayToggleVisible={false}
        renderWarning={null}
        settings={DEFAULT_AIRBOX_VISUALIZATION}
        target={AIRBOX_VISUALIZATION_TARGET}
      />,
    );

    expect(html).toContain('aria-label="Toggle target visibility"');
    expect(html).toContain(">Visible</button>");
    expect(html).toContain(">Vectors</button>");
    expect(html).not.toContain('aria-label="Toggle surface shading"');
    expect(html).not.toContain('aria-label="Toggle wireframe overlay"');
  });

  it("exposes FDM Airbox field vectors while retaining visibility and bounds", () => {
    const html = renderToStaticMarkup(
      <VisualizationDisplayPassesSection
        displaySettings={DEFAULT_FDM_UNIVERSE_OUTSIDE_SUPPORT_VISUALIZATION}
        passControlsDisabled={false}
        patch={vi.fn().mockResolvedValue(undefined)}
        isFieldPending={() => false}
        primitiveDisplayToggleVisible={false}
        renderWarning={null}
        settings={DEFAULT_FDM_UNIVERSE_OUTSIDE_SUPPORT_VISUALIZATION}
        target={FDM_UNIVERSE_OUTSIDE_SUPPORT_TARGET}
      />,
    );

    expect(html).toContain('aria-label="Toggle target visibility"');
    expect(html).toContain('aria-label="Toggle target bounds"');
    expect(html).toContain("Bounds opacity");
    expect(html).toContain("Toggle vector field arrows");
  });

  it("exposes only independent display overlays as pressed toggles", () => {
    const html = renderToStaticMarkup(
      <>
        <VisualizationToggleButton active label="Visible" onClick={vi.fn()} />
        <VisualizationToggleButton active={false} label="Vectors" onClick={vi.fn()} />
        <VisualizationToggleButton active label="Frame" onClick={vi.fn()} />
      </>,
    );

    expect(html).toContain('aria-pressed="true"');
    expect(html).toContain('aria-pressed="false"');
    expect(html).toContain(">Visible</button>");
    expect(html).toContain(">Vectors</button>");
    expect(html).toContain(">Frame</button>");
  });

  it("announces why a disabled display control cannot be changed", () => {
    const html = renderToStaticMarkup(
      <VisualizationToggleButton
        active={false}
        disabled
        disabledDescription="Enable Visible to change display passes."
        label="Wireframe"
        onClick={vi.fn()}
      />,
    );

    expect(html).toContain("disabled");
    expect(html).toContain("aria-describedby");
    expect(html).toContain("Enable Visible to change display passes.");
  });

  it("announces Visible before Vectors when a hidden target disables vector controls", () => {
    expect(
      visualizationSectionDisabledDescription({
        disabled: true,
        pending: false,
        requiredPass: "Vectors",
        requiredPassEnabled: true,
        targetVisible: false,
      }),
    ).toBe("Enable Visible to change display passes.");

    expect(
      visualizationSectionDisabledDescription({
        disabled: true,
        pending: false,
        requiredPass: "Vectors",
        requiredPassEnabled: false,
        targetVisible: true,
      }),
    ).toBe("Enable the Vectors display pass to change its effective settings.");
  });

  it("renders projection and color choices as labelled radio groups", () => {
    const html = renderToStaticMarkup(
      <>
        <VisualizationRadioGroup
          items={[
            { label: "Raw nodal", value: "raw" },
            { label: "Surface projected", value: "projected" },
          ]}
          label="Projection"
          value="raw"
          onValueChange={vi.fn()}
        />
        <VisualizationRadioGroup
          items={[
            { label: "Orientation", value: "orientation" },
            { label: "Mono", value: "mono" },
          ]}
          label="Vector coloring"
          value="orientation"
          onValueChange={vi.fn()}
        />
      </>,
    );

    expect(html).toContain('role="radiogroup"');
    expect(html).toContain('aria-label="Projection"');
    expect(html).toContain('aria-label="Vector coloring"');
    expect(html).toContain('data-slot="inspector-property-row"');
    expect(html).toContain('data-slot="segmented-control"');
    expect(html).toContain('role="radio"');
    expect(html).toContain('aria-checked="true"');
  });

  it("renders the FEM wireframe mesh choices as an accessible Surface/Full radio group", () => {
    const html = renderToStaticMarkup(
      <VisualizationWireframeGeometryScopeSection
        passControlsDisabled={false}
        isFieldPending={() => false}
        patch={vi.fn().mockResolvedValue(undefined)}
        settings={DEFAULT_OBJECT_VISUALIZATION}
      />,
    );

    expect(html).toContain("Wireframe mesh");
    expect(html).toContain("Surface mesh");
    expect(html).toContain("Full volume mesh");
    expect(html).toContain("lighter surface preview");
    expect(html).toContain("selected edge set returns");
    expect(html).toContain('role="radiogroup"');
    expect(html).toContain('aria-label="Wireframe mesh"');
    expect(html).toContain('aria-checked="true"');
  });

  it("moves radio selection with horizontal arrow keys", () => {
    const values = ["surface", "surface+edges", "wireframe"] as const;

    expect(nextVisualizationRadioValue(values, "surface", "ArrowRight")).toBe(
      "surface+edges",
    );
    expect(nextVisualizationRadioValue(values, "surface", "ArrowLeft")).toBe(
      "wireframe",
    );
    expect(nextVisualizationRadioValue(values, "wireframe", "Home")).toBe(
      "surface",
    );
    expect(nextVisualizationRadioValue(values, "surface", "End")).toBe(
      "wireframe",
    );
  });

  it("renders render modes with a roving keyboard tab stop", () => {
    const html = renderToStaticMarkup(
      <VisualizationRenderModeSection
        settings={DEFAULT_AIRBOX_VISUALIZATION}
        displaySettings={DEFAULT_AIRBOX_VISUALIZATION}
        passControlsDisabled={false}
        isFieldPending={() => false}
        patch={vi.fn().mockResolvedValue(undefined)}
        target={AIRBOX_VISUALIZATION_TARGET}
      />,
    );

    expect(html).toContain('role="radiogroup"');
    expect(html).toContain('role="radio"');
    expect(html).toContain('tabindex="0"');
    expect(html).toContain('tabindex="-1"');
  });

  it("lets a visible retained airbox switch between Wireframe, Points and Off while its topology is stale", () => {
    const render = (visible: boolean, pending: boolean) => renderToStaticMarkup(
      <VisualizationRenderModeSection
        settings={{ ...DEFAULT_AIRBOX_VISUALIZATION, visible }}
        displaySettings={{ ...DEFAULT_AIRBOX_VISUALIZATION, visible }}
        passControlsDisabled
        staleAirboxPreview
        isFieldPending={() => pending}
        patch={vi.fn()}
        target={AIRBOX_VISUALIZATION_TARGET}
      />,
    );
    const preview = render(true, false);
    expect(preview).toContain('aria-label="Wireframe"');
    expect(preview).toContain('aria-label="Off"');
    expect(preview).toContain('aria-label="Points"');
    expect(preview).not.toContain("disabled=");
    expect(render(false, false)).toContain("disabled=");
    expect(render(true, true)).toContain("disabled=");
  });

  it("keeps Shaded selected while its surface is waiting for a quantity", () => {
    const settings = {
      ...DEFAULT_OBJECT_VISUALIZATION,
      activeQuantityId: "",
      pointsVisible: false,
      shaderVisible: true,
      surfaceColorSource: "colormap" as const,
      wireframeVisible: false,
    };
    const effective = resolveEffectiveVisualizationSettings(settings);
    expect(effective.shaderVisible).toBe(false);
    const html = renderToStaticMarkup(
      <VisualizationRenderModeSection
        settings={settings}
        displaySettings={effective}
        isFieldPending={() => false}
        passControlsDisabled={false}
        patch={vi.fn()}
        target={{ kind: "object", id: "film" }}
      />,
    );
    expect(html).toContain('aria-checked="true" aria-label="Shaded"');
    expect(html).toContain('aria-checked="false" aria-label="Off"');
  });

  it("gives color picker and text input distinct accessible names", () => {
    const html = renderToStaticMarkup(
      <ColorField disabled={false} label="Wireframe color" value="#123456" onChange={vi.fn()} />,
    );

    expect(html).toContain('aria-label="Wireframe color picker"');
    expect(html).toContain('aria-label="Wireframe color value"');
    expect(html).toContain('class="fm-inspector-color-value__swatch"');
    expect(html).toContain('data-slot="inspector-property-row"');
    expect(html).toContain('data-slot="visualization-color-control"');

    const tokenHtml = renderToStaticMarkup(
      <ColorField
        disabled={false}
        label="Surface color"
        value="var(--fm-surface-magnetic)"
        onChange={vi.fn()}
      />,
    );
    expect(tokenHtml).toContain('placeholder="Theme · surface magnetic"');
    expect(tokenHtml).toContain('style="background:var(--fm-surface-magnetic)"');
  });

  it("renders numeric visualization controls as labelled Radix sliders", () => {
    const html = renderToStaticMarkup(
      <NumberField
        label="Vector alpha"
        max={100}
        min={0}
        unit="%"
        value={72}
        onChange={vi.fn()}
      />,
    );

    expect(html).toContain('data-slot="inspector-property-row"');
    expect(html).toContain('data-slot="visualization-number-control"');
    expect(html).toContain('aria-label="Vector alpha"');
    expect(html).toContain('role="slider"');
    expect(html).toContain('aria-valuemin="0"');
    expect(html).toContain('aria-valuemax="100"');
    expect(html).toContain("72%");
  });

  it("exposes rejected target mutations with an explicit recovery action", () => {
    const html = renderToStaticMarkup(
      <VisualizationOverridesSection
        childRegionOverrideCount={0}
        childRegionTargets={0}
        feedback={null}
        mutationError="display update rejected"
        mutationStatus="rejected"
        onReset={vi.fn()}
        onResetChildRegions={vi.fn()}
        onRetry={vi.fn()}
        childRegionPending={false}
        resetLabel="Reset display"
      />,
    );

    expect(html).toContain("display update rejected");
    expect(html).toContain("Retry display update");
    expect(html).not.toContain('disabled=""');
  });
});
