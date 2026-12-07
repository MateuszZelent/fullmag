import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { PlanarColorLegend, PlanarLayerLegendList, type PlanarLayerLegendEntry } from "./PlanarColorLegend";

describe("PlanarColorLegend", () => {
  it("renders the scalar identity, horizontal viridis ramp, and display-unit limits", () => {
    const html = renderToStaticMarkup(
      <PlanarColorLegend
        colormap="viridis"
        component="magnitude"
        legendUnit="kA/m"
        probeScale={1e-3}
        quantityId="m"
        range={{ max: 2_000, min: -1_000 }}
      />,
    );

    expect(html).toContain('aria-label="Scalar color range"');
    expect(html).toContain("Rendered range");
    expect(html).toContain("-1 kA/m");
    expect(html).toContain("2 kA/m");
    expect(html).toContain('data-colormap="viridis"');
    expect(html).toContain("linear-gradient(to right");
  });

  it("renders one compact card per drawn layer and hides the stack with the legend toggle", () => {
    const layers: PlanarLayerLegendEntry[] = [
      { id: "object:film", colormap: "hsl_direction", component: "magnitude", legendUnit: "1", probeScale: 1, quantityId: "m", range: null, targetLabel: "film" },
      { id: "airbox", colormap: "viridis", component: "magnitude", legendUnit: "A/m", probeScale: 1, quantityId: "H_demag", range: { min: 0, max: 1 }, targetLabel: "Airbox" },
    ];
    const html = renderToStaticMarkup(<PlanarLayerLegendList layers={layers} visible />);
    expect(html.match(/fm-field-map__colorbar--compact/g)).toHaveLength(2);
    expect(html.indexOf("film")).toBeLessThan(html.indexOf("Airbox"));
    expect(html).not.toContain("Hue: angle in XY");
    expect(html).toContain("+x");
    expect(html).toContain("+y");
    expect(html).toContain("−x");
    expect(html).toContain("−y");
    expect(renderToStaticMarkup(<PlanarLayerLegendList layers={layers} visible={false} />)).toBe("");
  });

  it("renders interactive range mode buttons and dimensionless unit fallback when callbacks are provided (2D-05)", () => {
    const html = renderToStaticMarkup(
      <PlanarColorLegend
        colormap="coolwarm"
        component="z"
        legendUnit=""
        probeScale={1}
        quantityId="m"
        range={{ max: 1, min: -1 }}
        rangeMode="symmetric"
        onColormapChange={() => undefined}
        onRangeChange={() => undefined}
      />,
    );
    expect(html).toContain('aria-label="Color range mode"');
    expect(html).toContain(">Auto<");
    expect(html).toContain(">Sym<");
    expect(html).toContain(">Man<");
    expect(html).toContain('data-interactive="true"');
    expect(html).not.toContain("unit unknown");
  });

  it("renders cyclic twilight stops in the legend gradient instead of falling back to viridis", () => {
    const html = renderToStaticMarkup(
      <PlanarColorLegend
        colormap="twilight"
        component="z"
        legendUnit="rad"
        probeScale={1}
        quantityId="m"
        range={{ min: -Math.PI, max: Math.PI }}
      />,
    );

    expect(html).toContain('data-colormap="twilight"');
    expect(html).toContain("rgb(47, 20, 54)");
    expect(html).toContain("rgb(226, 217, 226)");
    expect(html).not.toContain("rgb(68, 1, 84)");
  });

  it("supports docked-right vertical and docked-bottom embedded layouts, hide/layout actions, and compact scientific formatting", () => {
    const verticalHtml = renderToStaticMarkup(
      <PlanarColorLegend
        colormap="plasma"
        component="magnitude"
        layout="docked-right"
        legendUnit="1"
        probeScale={1}
        quantityId="analysis:eigen:sample-0000:mode-0002"
        range={{ min: 0, max: 41_720_000_000 }}
        targetLabel="Mode 3 (1.09 GHz)"
        onHide={() => undefined}
        onLayoutChange={() => undefined}
        onRangeChange={() => undefined}
      />,
    );
    expect(verticalHtml).toContain('data-colorbar-layout="docked-right"');
    expect(verticalHtml).toContain("linear-gradient(to top");
    expect(verticalHtml).toContain("4.17e10");
    expect(verticalHtml).not.toContain("analysis:eigen:sample-0000:mode-0002");
    expect(verticalHtml).toContain('aria-label="Hide colorbar"');

    const bottomHtml = renderToStaticMarkup(
      <PlanarColorLegend
        colormap="rdbu"
        component="z"
        layout="docked-bottom"
        legendUnit="1"
        probeScale={1}
        quantityId="analysis:eigen:sample-0000:mode-0002"
        range={{ min: -41_720_000_000, max: 41_720_000_000 }}
        targetLabel="Mode 3 (1.09 GHz)"
        onHide={() => undefined}
        onLayoutChange={() => undefined}
      />,
    );
    expect(bottomHtml).toContain('data-colorbar-layout="docked-bottom"');
    expect(bottomHtml).toContain("linear-gradient(to right");
    expect(bottomHtml).toContain("Mode 3 (1.09 GHz)");
    expect(bottomHtml).toContain("-4.17e10");
    expect(bottomHtml).toContain("4.17e10");
  });
});
