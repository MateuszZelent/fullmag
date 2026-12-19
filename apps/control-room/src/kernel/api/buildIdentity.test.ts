import { describe, expect, it } from "vitest";
import { parseBuildIdentity } from "./buildIdentity";

describe("build identity", () => {
  it("extracts only the live API extension, never the full schema", () => {
    const gitCommit = "a".repeat(40);
    const sourceSnapshot = "b".repeat(64);
    const builtAtUtc = "2026-12-19T23:59:58Z";
    expect(parseBuildIdentity({ paths: {}, "x-fullmag-build-identity": {
      git_commit: gitCommit, built_at_utc: builtAtUtc,
      worktree_state: "dirty", source_snapshot_sha256: sourceSnapshot,
    } })).toEqual({ gitCommit, builtAtUtc, sourceSnapshot, worktreeState: "dirty" });
  });

  it("does not display placeholders or invent a date when provenance is missing", () => {
    for (const payload of [null, {}, { "x-fullmag-build-identity": {
      git_commit: "generated-artifact", built_at_utc: "generated-artifact",
      source_snapshot_sha256: "invalid", worktree_state: "generated-artifact",
    } }]) expect(parseBuildIdentity(payload)).toBeNull();
    expect(parseBuildIdentity({ "x-fullmag-build-identity": {
      git_commit: "abcdef012345", built_at_utc: "2026-02-31T12:00:00Z",
    } })).toEqual({ gitCommit: "abcdef012345", builtAtUtc: null, worktreeState: null, sourceSnapshot: null });
  });
});
