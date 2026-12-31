import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { TextureQualificationTable, TextureSummaryTable } from "./components/TextureMeasurementPanel";
import type { TextureMeasurementResult } from "./textureDomainMeasurements";

const result = (summary: Record<string, unknown>): TextureMeasurementResult =>
  ({resultId:"result-1", summary, blocks:[], unavailable:[]});

describe("measurement evidence presentation", () => {
  it("shows candidate screening and missing values without claiming coupling", () => {
    const html = renderToStaticMarkup(<TextureQualificationTable result={result({bicoherence_evidence:{
      drive_evidence:{source_id:"drive-1"}, spatial_evidence:{source_id:"mesh-run"}, drive_qualified:true,
      candidate_qualifications:[{f_pump_hz:3, f_1_hz:1, f_2_hz:2, mode_overlap:[0.9, null, 1],
        angular_purity:[null, null, null], spatial_rule_satisfied:null, drive_qualified:true,
        direct_drive_detected:false, confirmed_3ms:false}],
    }})} />);
    expect(html).toContain("drive-1");
    expect(html).toContain("mesh-run");
    expect(html).toContain("Unavailable");
    expect(html).toContain("Confirmation does not establish causal coupling");
    expect(html).toContain("No");
  });

  it("keeps unqualified diffusion and absent polarity evidence unavailable", () => {
    const html = renderToStaticMarkup(<TextureSummaryTable result={result({
      msd_analysis:{dimension:2, independent_sample_count:3, removal_method:"drift",
        lab_is_diffusive_qualified:false, lab_diffusion_m2_s:null, lab_reason_code:"insufficient_samples"},
      orbit_phases:{track_ids:["A"], polarities:[-1], polarity_sources:["operator_declared"]},
    })} />);
    expect(html).toContain("insufficient_samples");
    expect(html).toContain("Unavailable");
    expect(html).toContain("operator_declared");
    expect(html).toContain("D (m²/s)");
  });

  it("labels the data used in this result even if the input selection has changed", () => {
    for (const [signal_kind, label] of [["track_x","Track x (m)"], ["track_y","Track y (m)"],
      ["recorded_readout","Recorded magnetization"], ["recorded_3ms","Spatial hypotheses"],
      ["supplied_signal","Operator signal"], [undefined,"Signal source unavailable"]]) {
      const html = renderToStaticMarkup(<TextureQualificationTable
        result={result({bicoherence_evidence:{signal_kind}})} />);
      expect(html).toContain(label);
    }
  });

  it("labels measured crossing gaps and energy switches with their units", () => {
    const html = renderToStaticMarkup(<TextureSummaryTable result={result({
      branch_tracking:{parameter_name:"field", parameter_units:"T", anticrossings:[{
        branch_low_id:1, branch_high_id:2, gap_2g_hz:4, center_frequency_hz:9,
      }]},
      core_energy_polarity:{track_id:"A", source_id:"S", energy_scope:"core_aperture",
        aperture_radius_m:1e-8, switch_events:[{switch_time_s:1, energy_drop_j:2e-20,
          three_core_count_candidate:true}]},
    })} />);
    expect(html).toContain("Gap 2g (Hz)");
    expect(html).toContain("core_aperture");
    expect(html).toContain("Drop (J)");
    expect(html).toContain("Three-core count candidate");
  });
});
