// @vitest-environment jsdom
import { act, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";

import { instanceTabVisibility } from "@/kernel/layout/instanceTabVisibility";

import { useComputeRefresh, useComputeSamplingDelay } from "./useComputeSampling";

afterEach(() => {
  instanceTabVisibility.resetForTests();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("slows down the summary, pauses in the background and refreshes once on return", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  const focus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
  const sample = vi.fn();
  const root = createRoot(document.createElement("div"));
  const advance = (ms: number) => act(() => { vi.advanceTimersByTime(ms); });
  function Reading({ details }: { details: boolean }) {
    const delay = useComputeSamplingDelay(details);
    useComputeRefresh(delay, sample);
    return null;
  }
  const render = (details: boolean) => act(() => {
    root.render(<StrictMode><Reading details={details} /></StrictMode>);
  });
  render(false);
  advance(60_000);
  expect(sample).toHaveBeenCalledTimes(4);
  render(true);
  advance(0);
  expect(sample).toHaveBeenCalledTimes(5);
  advance(10_000);
  expect(sample).toHaveBeenCalledTimes(7);

  focus.mockReturnValue(false);
  act(() => { window.dispatchEvent(new Event("blur")); });
  advance(60_000);
  expect(sample).toHaveBeenCalledTimes(7);
  hidden.mockReturnValue(true);
  act(() => { document.dispatchEvent(new Event("visibilitychange")); });
  focus.mockReturnValue(true);
  act(() => { window.dispatchEvent(new Event("focus")); });
  advance(60_000);
  expect(sample).toHaveBeenCalledTimes(7);
  hidden.mockReturnValue(false);
  act(() => {
    document.dispatchEvent(new Event("visibilitychange"));
    window.dispatchEvent(new Event("focus"));
  });
  advance(0);
  expect(sample).toHaveBeenCalledTimes(8);
  act(() => { instanceTabVisibility.setVisible(false); });
  advance(60_000);
  expect(sample).toHaveBeenCalledTimes(8);
  act(() => { instanceTabVisibility.setVisible(true); });
  advance(0);
  expect(sample).toHaveBeenCalledTimes(9);
  render(false);
  advance(14_999);
  expect(sample).toHaveBeenCalledTimes(9);
  act(() => { root.unmount(); });
  advance(60_000);
  expect(sample).toHaveBeenCalledTimes(9);
});
