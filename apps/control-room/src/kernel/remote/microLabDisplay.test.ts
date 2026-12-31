import { expect, it } from "vitest";

import { microLabMessage } from "./microLabDisplay";

it("normalizes legacy service names without renaming identifiers or folder paths", () => {
  expect(microLabMessage("PCSS MicroLab is waiting for PCSS.")).toBe("MicroLab is waiting for MicroLab.");
  const reference = "Fullmag-PCSS-7/results/PCSS/a.zarr PCSS_CPU pcss_runner PCSS.msh";
  expect(microLabMessage(reference)).toBe(reference);
});
