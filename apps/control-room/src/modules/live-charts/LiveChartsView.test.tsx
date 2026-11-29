import { afterEach, describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";

import { LiveChartSignalBrowser } from "./components/LiveChartSignalBrowser";
import { resetLiveChartsUiStoreForTests } from "./liveChartsUiStore";
import { LiveChartsView } from "./LiveChartsView";
import type { LiveChartsViewProps } from "./liveChartsViewTypes";

const noop = () => undefined;
const props: LiveChartsViewProps = {
  descriptorId: "magnetization",
  fitRequest: 0,
  isFollowing: true,
  onDescriptorChange: noop,
  onExport: noop,
  onFit: noop,
  onChartSelected: noop,
  onPointSelected: noop,
  onRangeSelected: noop,
  onRequestedExportHandled: noop,
  onSeriesChange: noop,
  onToggleFollow: noop,
  presentation: { kind: "ready", revision: 7 },
  selectedSeriesIds: ["mx"],
  series: [
    {
      id: "mx",
      label: "mx",
      quantity: "mx",
      unit: "1",
      xUnit: "s",
      points: [{ rowIndex: 0, x: 1e-9, y: 0.98 }],
      source: { kind: "data.table.rows", resourceKey: "table", tableId: "default" },
      status: "ready",
    },
    {
      id: "energy",
      label: "Total energy",
      quantity: "energy",
      unit: "J",
      xUnit: "s",
      points: [{ rowIndex: 0, x: 1e-9, y: 1e-18 }],
      source: { kind: "data.table.rows", resourceKey: "table", tableId: "default" },
      status: "ready",
    },
  ],
  title: "Magnetization",
  xAxisLabel: "Time",
  xAxisId: "t",
  xAxisOptions: [
    { id: "t", label: "Time (s)" },
    { id: "step", label: "Step" },
  ],
  onXAxisChange: noop,
  range: { mode: "follow" },
  onRangeChange: noop,
};

afterEach(() => {
  resetLiveChartsUiStoreForTests();
});

describe("Live Charts workspace", () => {
  it("offers compact shadcn command bar, horizontal-axis, sample-window, and inline legend controls without hardcoded study tabs", () => {
    const html = renderToStaticMarkup(<LiveChartsView {...props} />);
    expect(html).toContain('aria-label="Chart preset"');
    expect(html).toContain('aria-label="Horizontal axis"');
    expect(html).toContain('aria-label="Sample window"');
    expect(html).toContain("Overview");
    expect(html).toContain("0.98");
    expect(html.match(/class="fm-lc-pane"/g)).toHaveLength(1);
    expect(html).not.toContain("Magnetization — J");
    expect(html).not.toContain("Hysteresis");
    expect(html).not.toContain("FMR");
  });

  it("mounts Hysteresis and FMR study tabs strictly dynamically when activeStudyModules enables them", () => {
    const html = renderToStaticMarkup(
      <LiveChartsView
        {...props}
        activeStudyModules={{
          fmr: { label: "FMR Spectrum", stageId: "stage-fmr" },
          hysteresis: { label: "Hysteresis Loop", stageId: "stage-hyst" },
        }}
      />,
    );
    expect(html).toContain('data-preset="hysteresis"');
    expect(html).toContain('data-preset="fmr"');
  });

  it("renders empty-selection guidance and disables Fit and Export when nothing is selected", () => {
    const html = renderToStaticMarkup(<LiveChartsView {...props} selectedSeriesIds={[]} />);
    expect(html).toContain("Select at least one signal");
    expect(html).toMatch(/<button[^>]*aria-label="Fit"[^>]*disabled/);
    expect(html).toMatch(/<button[^>]*aria-label="Export and analysis handoff"[^>]*disabled/);
  });

  it("communicates paused state and +N new pill independently from live controls", () => {
    const html = renderToStaticMarkup(
      <LiveChartsView
        {...props}
        isFollowing={false}
        pausedNewCount={5}
        presentation={{ kind: "paused", visibleRevision: 7, latestKnownRevision: 8 }}
      />,
    );
    expect(html).toContain('aria-label="Follow"');
    expect(html).toContain("Paused · +5 new · Resume");
    expect(html).toContain("0.98");
  });

  it("exposes search and bulk signal controls in LiveChartSignalBrowser for the Explorer rail", () => {
    const html = renderToStaticMarkup(<LiveChartSignalBrowser />);
    expect(html).toContain('aria-label="Search signals"');
    expect(html).toContain("Latest sample");
    expect(html).toContain("Open");
  });
});
