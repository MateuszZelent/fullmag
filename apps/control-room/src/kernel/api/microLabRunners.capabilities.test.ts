import { describe, expect, it } from "vitest";

import {
  runnerDeviceCapabilities,
  runnerSupportsCapability,
} from "./microLabRunners";

describe("MicroLab runner solver capabilities", () => {
  it("maps legacy lanes to the allocation's primary GPU device", () => {
    expect(runnerDeviceCapabilities(
      ["fdm:double", "fem:double", "fdm:single"],
      "proxima",
    )).toEqual([{
      device: "gpu",
      label: "GPU",
      capabilities: [
        { solver: "fdm", precision: "double", label: "FDM · Double" },
        { solver: "fdm", precision: "single", label: "FDM · Single" },
        { solver: "fem", precision: "double", label: "FEM · Double" },
      ],
    }]);
  });

  it("maps legacy lanes on CPU-only allocations to CPU", () => {
    expect(runnerDeviceCapabilities(["fdm:double", "fem:single"], "standard")).toMatchObject([
      { device: "cpu", label: "CPU" },
    ]);
    expect(runnerDeviceCapabilities(["fem:single"], "proxima-cpu")[0]?.capabilities[0]).toMatchObject({
      solver: "fem",
      precision: "single",
    });
  });

  it("adds only explicitly reported CPU combinations to a Proxima GPU allocation", () => {
    const groups = runnerDeviceCapabilities(
      ["fdm:double", "cpu:fdm:double", "cpu:fem:double"],
      "proxima",
    );
    expect(groups.map((group) => group.device)).toEqual(["cpu", "gpu"]);
    expect(groups[0]?.capabilities.map((capability) => capability.label)).toEqual([
      "FDM · Double",
      "FEM · Double",
    ]);
    expect(runnerSupportsCapability(["fdm:double", "cpu:fdm:double"], "proxima", "cpu", "fdm", "double")).toBe(true);
    expect(runnerSupportsCapability(["fdm:double"], "proxima", "cpu", "fdm", "double")).toBe(false);
  });

  it("ignores unknown lane strings instead of inferring solver or device support", () => {
    const lanes = ["cuda:double", "fdm:half", "gpu:fdm:double", "cpu:thermal:double", "cpu:fem:single", "cpu:fdm:single"];
    expect(runnerDeviceCapabilities(lanes, "proxima")).toEqual([]);
    expect(runnerSupportsCapability(lanes, "proxima", "gpu", "fdm", "double")).toBe(false);
  });
});
