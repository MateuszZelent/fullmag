import { afterEach, describe, expect, it, vi } from "vitest";

import type { TopologicalPptxExportReceiptV2 } from "@/kernel/api/apiTypes";

import { downloadVerifiedTextureReport, sha256HexSync } from "./magneticTexturesReportDownload";

const abc = new TextEncoder().encode("abc");
const receipt = {
  report_id: "report-1",
  size_bytes: 3,
  sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
  verified_zip_integrity: true,
} as TopologicalPptxExportReceiptV2;

afterEach(() => vi.unstubAllGlobals());

describe("verified magnetic texture report downloads", () => {
  it("checks the receipt before saving the exact downloaded bytes", async () => {
    vi.stubGlobal("crypto", undefined);
    expect(sha256HexSync(abc)).toBe(receipt.sha256);
    const blob = new Blob(["abc"]);
    const fetch = vi.fn(async () => ({ blob, fileName: "report.pptx" }));
    const save = vi.fn();
    await downloadVerifiedTextureReport(receipt, fetch, save);
    expect(fetch).toHaveBeenCalledWith("report-1");
    expect(save).toHaveBeenCalledOnce();
    expect(save).toHaveBeenCalledWith(blob, "report.pptx");
  });

  it("does not save a verified report after its workspace changes during download", async () => {
    const save = vi.fn();
    const fetch = vi.fn(async () => ({ blob: new Blob(["abc"]), fileName: "report.pptx" }));
    await expect(downloadVerifiedTextureReport(receipt, fetch, save, async () => false))
      .rejects.toThrow("workspace changed");
    expect(save).not.toHaveBeenCalled();
  });

  it("never saves a truncated or altered report", async () => {
    const save = vi.fn();
    for (const [bytes, reason] of [["ab", "size"], ["abd", "SHA-256"]] as const) {
      const fetch = vi.fn(async () => ({ blob: new Blob([bytes]), fileName: null }));
      await expect(downloadVerifiedTextureReport(receipt, fetch, save)).rejects.toThrow(reason);
    }
    expect(save).not.toHaveBeenCalled();
  });

  it("rejects an unverified receipt without downloading", async () => {
    const fetch = vi.fn();
    const save = vi.fn();
    await expect(downloadVerifiedTextureReport({ ...receipt, verified_zip_integrity: false }, fetch, save))
      .rejects.toThrow("receipt");
    expect(fetch).not.toHaveBeenCalled();
    expect(save).not.toHaveBeenCalled();
  });
});
