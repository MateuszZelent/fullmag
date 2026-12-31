// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import { magneticTexturesStore } from "../magneticTexturesStore";
import { triggerBrowserBlobDownload } from "../magneticTexturesModel";
import type { MagneticTextureTrackSeries } from "../magneticTexturesTypes";
import { TextureDataExportPanel } from "./TextureDataExportPanel";

vi.mock("../magneticTexturesModel", async importOriginal => ({
  ...await importOriginal<typeof import("../magneticTexturesModel")>(),
  triggerBrowserBlobDownload:vi.fn(),
}));

const point = {sampleIndex:0,frameId:"f",trackId:"A",segmentId:"s",timeS:1e-12,
  xM:0,yM:0,unwrappedXM:1e-9,unwrappedYM:2e-9,imageShift:[0,0] as const,
  vxMS:3,vyMS:4,qLocal:1,polarity:null,circulation:null,helicityRad:null,radiusM:4e-9,
  semiAxesM:null,orientationRad:null,circularity:null,wallWidthM:null,energyJ:null,qualityCode:"ok"};
const tracks: readonly MagneticTextureTrackSeries[] = ["A","B"].map(id => ({
  trackId:id,label:id,objectId:"obj",textureClass:"skyrmion",points:[{...point,trackId:id}],
}));

afterEach(() => {
  magneticTexturesStore.resetToDefault();
  vi.clearAllMocks();
});

describe("texture export panel", () => {
  it("never exports the active result as a different selected result", () => {
    (globalThis as {IS_REACT_ACT_ENVIRONMENT?:boolean}).IS_REACT_ACT_ENVIRONMENT = true;
    magneticTexturesStore.resetToDefault();
    magneticTexturesStore.patchState({tracks,selectedTrackIds:["A"],spatialResultId:"new"});
    magneticTexturesStore.patchReportConfig({resultId:"old"});
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    try {
      act(() => root.render(<TextureDataExportPanel />));
      const button = (label: string) => Array.from(container.querySelectorAll("button"))
        .find(b=>b.textContent?.trim() === label)!;
      expect(button("CSV (SI)").disabled).toBe(true);
      expect(container.querySelector("svg[role=img]")).toBeNull();
      expect(container.textContent).toContain("Selected result data are unavailable.");
    } finally {
      act(() => root.unmount());
      container.remove();
    }
  });
  it("uses the chosen tracks for downloads and previews a measured vector plot", () => {
    (globalThis as {IS_REACT_ACT_ENVIRONMENT?:boolean}).IS_REACT_ACT_ENVIRONMENT = true;
    magneticTexturesStore.resetToDefault();
    magneticTexturesStore.patchState({tracks,selectedTrackIds:["A"]});
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    try {
      act(() => root.render(<TextureDataExportPanel />));
      expect(container.querySelectorAll("input[type=checkbox]:checked")).toHaveLength(1);
      expect(container.querySelector("svg[role=img]")).not.toBeNull();
      const buttons = Array.from(container.querySelectorAll("button"));
      const button = (label: string) => buttons.find(b=>b.textContent?.trim() === label)!;
      act(() => button("CSV (SI)").click());
      expect(triggerBrowserBlobDownload).toHaveBeenCalledWith(expect.any(Blob),"magnetic_texture_tracks_si.csv");
      act(() => button("SVG").click());
      expect(triggerBrowserBlobDownload).toHaveBeenCalledWith(expect.any(Blob),"magnetic_texture_trajectory.svg");
      act(() => button("Clear").click());
      expect(button("CSV (SI)").disabled).toBe(true);
      expect(button("SVG").disabled).toBe(true);
      expect(container.textContent).toContain("No finite measurements");
      act(() => button("Select all").click());
      expect(container.querySelectorAll("input[type=checkbox]:checked")).toHaveLength(2);
    } finally {
      act(() => root.unmount());
      container.remove();
    }
  });
});
