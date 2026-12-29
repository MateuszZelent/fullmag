// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { RecordedTextureModesPanel } from "./components/RecordedTextureModesPanel";

const fixture = vi.hoisted(() => {
  const points = Array.from({length:101}, (_, i) => ({sequence:i, sampleIndex:i, frameId:"f"+i,
    trackId:"core", segmentId:"s", timeS:i*1e-12, xM:1e-9, yM:2e-9, qualityCode:"ok"}));
  const state = {spatialSupport:{object_id:"film", plane:"xy", origin_m:[0,0,0], u_axis:[1,0,0],
    v_axis:[0,1,0], normal:[0,0,1], slice_offset_m:2e-9, cell_size_m:[2e-9,2e-9]},
    provenance:{discretization:"fdm"}, tracks:[{trackId:"core", label:"Core", objectId:"film", points}],
    focusedTrackId:"core", inspectedFrameIndex:7};
  return {state, source:{kind:"standalone-file",format:"zarr_v2",id:"field",path:"/field.zarr",label:"field"},
    runAnalysis:vi.fn(async () => undefined), getBaseTrackParameters:vi.fn(() => ({}))};
});
vi.mock("@/kernel/KernelContext", async () => {
  const {createContext} = await import("react");
  return {KernelContext:createContext({api:{}})};
});
vi.mock("@/kernel/analysis", () => ({
  useAnalysisContextSelector:(select: (s: {activeSource: typeof fixture.source}) => unknown) =>
    select({activeSource:fixture.source}),
}));
vi.mock("./magneticTexturesStore", () => ({
  magneticTexturesStore:{runAnalysis:fixture.runAnalysis, getBaseTrackParameters:fixture.getBaseTrackParameters},
  useMagneticTexturesSelector:(select: (s: typeof fixture.state) => unknown) => select(fixture.state),
}));

let root: Root;
let host: HTMLDivElement;
beforeEach(() => {
  (globalThis as {IS_REACT_ACT_ENVIRONMENT?:boolean}).IS_REACT_ACT_ENVIRONMENT = true;
  fixture.runAnalysis.mockClear();
  fixture.state.provenance.discretization = "fdm";
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});
afterEach(() => {act(() => root.unmount()); host.remove();});

describe("recorded profile form", () => {
  it("submits a source-bound request with the selected frame and SI frequencies", async () => {
    act(() => root.render(<RecordedTextureModesPanel />));
    const input = host.querySelector<HTMLInputElement>('input:not([type="number"])')!;
    const setValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    act(() => {setValue.call(input, "50, 80"); input.dispatchEvent(new Event("input", {bubbles:true}));});
    await act(async () => {host.querySelector("form")!.dispatchEvent(new Event("submit", {bubbles:true,cancelable:true}));});
    expect(fixture.runAnalysis).toHaveBeenCalledWith({}, "classify_modes", expect.objectContaining({
      object_id:"film", track_id:"core", frame_id:"f7",
      recorded_modes:{frequencies_hz:[50e9,80e9],equilibrium_frame_index:7},
      support:expect.objectContaining({plane:"xy",slice_mode:"coordinate",slice_coordinate_m:2e-9}),
    }));
  });
  it("disables the form for an unqualified FEM source", () => {
    fixture.state.provenance.discretization = "fem";
    act(() => root.render(<RecordedTextureModesPanel />));
    expect(host.querySelector("fieldset")?.disabled).toBe(true);
    expect(host.querySelector('[role="status"]')?.textContent).toContain("FDM xy");
  });
});
