import { renderToStaticMarkup } from "react-dom/server";
import { expect, it, vi } from "vitest";
import { useExecutionProfilesResource } from "./useExecutionProfilesResource";

const computeProfiles = vi.hoisted(() => vi.fn());
vi.mock("../KernelContext", () => ({
  useKernel: () => ({ api: { platform: { computeProfiles } } }),
}));
let load: (context: { signal: AbortSignal }) => Promise<unknown>;
vi.mock("./useResource", () => ({
  useResource: (options: { load: typeof load }) => { load = options.load; return {}; },
}));

function Probe() {
  useExecutionProfilesResource();
  return null;
}

it("restarts a catalogue exactly once on a paging conflict and discards older pages", async () => {
  renderToStaticMarkup(<Probe />);
  const conflict = Object.assign(new Error("revision changed"), { status: 409 });
  const first = { offset: 0, entries: ["old"], total: 2, next_offset: 1, revision: 1 };
  computeProfiles.mockResolvedValueOnce(first).mockRejectedValueOnce(conflict)
    .mockResolvedValueOnce({ ...first, entries: ["new"], total: 1, next_offset: null, revision: 2 });
  const signal = new AbortController().signal;
  await expect(load({ signal })).resolves.toMatchObject({ entries: ["new"], revision: 2 });
  expect(computeProfiles.mock.calls[2][0]).toEqual({ limit: 100 });
  computeProfiles.mockResolvedValueOnce(first).mockRejectedValueOnce(conflict)
    .mockResolvedValueOnce(first).mockRejectedValueOnce(conflict);
  await expect(load({ signal })).rejects.toBe(conflict);
  expect(computeProfiles).toHaveBeenCalledTimes(7);
});
