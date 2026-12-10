import { describe, expect, it } from "vitest";

import {
  getEigenmodeListFocusIndex,
  getEigenmodePageWindow,
} from "./eigensolveModeListNavigation";

describe("getEigenmodeListFocusIndex", () => {
  it("moves one roving tab stop with arrows and wraps at list boundaries", () => {
    expect(getEigenmodeListFocusIndex(0, 4, "ArrowDown")).toBe(1);
    expect(getEigenmodeListFocusIndex(3, 4, "ArrowRight")).toBe(0);
    expect(getEigenmodeListFocusIndex(0, 4, "ArrowUp")).toBe(3);
    expect(getEigenmodeListFocusIndex(2, 4, "ArrowLeft")).toBe(1);
  });

  it("supports Home and End and ignores unrelated keys", () => {
    expect(getEigenmodeListFocusIndex(2, 4, "Home")).toBe(0);
    expect(getEigenmodeListFocusIndex(2, 4, "End")).toBe(3);
    expect(getEigenmodeListFocusIndex(2, 4, "Enter")).toBeNull();
    expect(getEigenmodeListFocusIndex(0, 0, "ArrowDown")).toBeNull();
  });

  it("keeps every mode reachable through bounded pages", () => {
    expect(getEigenmodePageWindow(161, 0, 40)).toEqual({
      pageIndex: 0,
      pageCount: 5,
      start: 0,
      end: 40,
    });
    expect(getEigenmodePageWindow(161, 99, 40)).toEqual({
      pageIndex: 4,
      pageCount: 5,
      start: 160,
      end: 161,
    });
  });
});
