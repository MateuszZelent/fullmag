import { describe, expect, it } from "vitest";

import { MagneticTexturesModuleStore } from "./magneticTexturesStore";
import { buildCoreTracksChartOption, exportTracksToCsv } from "./magneticTexturesModel";

const palette = {
  series: ["#fff"], accent: "#fff", textSecondary: "#fff", textPrimary: "#fff",
  tooltipBackground: "#000", borderControl: "#fff", borderSubtle: "#fff", monoFontFamily: "monospace",
};

describe("portable report energy scope", () => {
  it("keeps the bundled FeGe total energy separate from local core energy", () => {
    const store = new MagneticTexturesModuleStore();
    const report = store.loadReferenceFeGeSkyrmionSample();
    const state = store.getSnapshot();
    expect(state.invariants.coreLocalEnergyJ).toBeNull();
    expect(state.tracks[0]?.points[0]?.energyJ).toBe(report.samples[0]?.energy_J);
    expect(state.tracks[0]?.energyScope).toBe("sample_total");
    expect(state.tracks[0]?.energySource).toBe(report.source);
    const chart = buildCoreTracksChartOption(state.tracks, "energy", [], palette as never) as unknown as {
      yAxis: { name: string }; series: { name: string }[];
    };
    expect(chart.yAxis.name).toBe("Energy (aJ)");
    expect(chart.series[0]?.name).toContain("Sample total energy");
    expect(exportTracksToCsv(state.tracks).split("\n")[0]).toContain("energy_scope,energy_source");
    expect(exportTracksToCsv(state.tracks).split("\n")[1]).toContain("sample_total,fig3_5.zarr");
  });

  it("does not infer a local or total scope for an arbitrary report", () => {
    const store = new MagneticTexturesModuleStore();
    store.loadSkyrmionReportText(JSON.stringify({schema:"fullmag.skyrmion.v1",source:"other",layer:0,
      samples:[{time_s:0,q:-1,x_m:0,y_m:0,vx_m_s:null,vy_m_s:null,energy_J:0,status:"ok"}]}));
    const state = store.getSnapshot();
    expect(state.invariants.coreLocalEnergyJ).toBeNull();
    expect(state.tracks[0]?.points[0]?.energyJ).toBe(0);
    expect(state.tracks[0]?.energyScope).toBe("unspecified");
    const chart = buildCoreTracksChartOption(state.tracks, "energy", [], palette as never) as unknown as {
      series: { name: string }[];
    };
    expect(chart.series[0]?.name).toContain("Report energy (scope unspecified)");
  });
});
