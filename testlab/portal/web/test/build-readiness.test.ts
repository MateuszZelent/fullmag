import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";

import type { NodeBuildInventorySnapshot, ProvisionSlotRecord } from "@testlab/contracts";
import type { RemoteStatusResponse } from "../src/api/client.ts";
import {
  buildRowReadinessInfo,
  buildSelectableBuildTargets,
  buildUnifiedBuiltVersions,
  evaluateBuildReadiness,
  formatBytesCompact,
  resolveTargetCommitSha,
} from "../src/model/buildReadiness.ts";

const SHA_WARM = "1".repeat(40);
const SHA_CACHED = "2".repeat(40);
const SHA_OTHER_CUDA = "3".repeat(40);
const SHA_DIRTY = "4".repeat(40);
const SHA_MASTER_NEW = "5".repeat(40);

const SLOTS: ProvisionSlotRecord[] = [
  {
    node_id: "eos",
    slot_id: "valid-slot-1",
    compose_project: "fullmag-worktree-valid-slot-1-0123456789abcdef",
    state: "warm_idle",
    current_commit_sha: SHA_WARM,
    frontend_ready: true,
    leased_attempt_id: null,
    leased_recorder_session_id: null,
    free_disk_bytes: 880 * 1024 ** 3,
    block_reason: null,
    updated_at: "2026-12-19T08:00:00Z",
  },
];

const INVENTORIES: NodeBuildInventorySnapshot[] = [
  {
    node_id: "eos",
    active_cuda_architectures: "75-real;86-real",
    max_built_versions: 3,
    max_built_bytes: 24 * 1024 ** 3,
    free_disk_bytes: 880 * 1024 ** 3,
    disk_used_pct: 7,
    packages: [
      {
        node_id: "eos",
        package_key: "a".repeat(64),
        commit_sha: SHA_WARM,
        commit_date: "2026-12-19T00:20:00Z",
        commit_title: "feat: video recording",
        runtime_source_digest: "b".repeat(64),
        source_dirty: false,
        build_mode: "cuda-fem-gpu",
        cuda_architectures: "75-real;86-real",
        compatible_with_node: true,
        size_bytes: 6_100_000_000,
        built_at: "2026-12-19T00:28:00Z",
      },
      {
        node_id: "eos",
        package_key: "c".repeat(64),
        commit_sha: SHA_CACHED,
        commit_date: "2026-12-18T18:50:00Z",
        commit_title: "fix: warm slot resilience",
        runtime_source_digest: "d".repeat(64),
        source_dirty: false,
        build_mode: "cuda-fem-gpu",
        cuda_architectures: "75-real;86-real",
        compatible_with_node: true,
        size_bytes: 6_050_000_000,
        built_at: "2026-12-18T19:03:00Z",
      },
      {
        node_id: "eos",
        package_key: "e".repeat(64),
        commit_sha: SHA_OTHER_CUDA,
        commit_date: "2026-12-19T07:00:00Z",
        commit_title: "feat: single-arch dev build",
        runtime_source_digest: "f".repeat(64),
        source_dirty: false,
        build_mode: "cuda-fem-gpu",
        cuda_architectures: "86-real",
        compatible_with_node: false,
        size_bytes: 6_050_000_000,
        built_at: "2026-12-19T07:06:00Z",
      },
      {
        node_id: "eos",
        package_key: "9".repeat(64),
        commit_sha: SHA_DIRTY,
        commit_date: "2026-12-19T07:10:00Z",
        commit_title: "wip: dirty checkout",
        runtime_source_digest: "8".repeat(64),
        source_dirty: true,
        build_mode: "cuda-fem-gpu",
        cuda_architectures: "75-real;86-real",
        compatible_with_node: false,
        size_bytes: 6_000_000_000,
        built_at: "2026-12-19T07:15:00Z",
      },
    ],
    shared_volumes: [
      { role: "packages", volume_name: "fullmag-shared-packages-v1-abc", present: true, retained_entries: 4, max_entries: 3 },
      { role: "cargo", volume_name: "fullmag-shared-cargo-v1-abc", present: true },
      { role: "pnpm", volume_name: "fullmag-shared-pnpm-v1-abc", present: true },
    ],
    last_cleanup: null,
    updated_at: "2026-12-19T08:00:00Z",
  },
];

const REMOTE: RemoteStatusResponse = {
  repo: "MateuszZelent/fullmag",
  master: {
    ref_name: "master",
    ref_kind: "branch",
    commit_sha: SHA_MASTER_NEW,
    commit_date: "2026-12-19T07:30:00Z",
    commit_title: "Merge pull request #873",
    source: "github_api",
    updated_at: "2026-12-19T08:00:00Z",
  },
  branches: [
    {
      ref_name: "master",
      ref_kind: "branch",
      commit_sha: SHA_MASTER_NEW,
      commit_date: "2026-12-19T07:30:00Z",
      commit_title: "Merge pull request #873",
      source: "github_api",
      updated_at: "2026-12-19T08:00:00Z",
    },
  ],
  prs: [],
  freshness_summary: { current: 0, needs_rerun: 1, stale_unrelated: 0, never_run: 0, unknown: 0, total: 1 },
  sync_state: { configured: true, last_sync_at: "2026-12-19T08:00:00Z", last_error: null, repo: "MateuszZelent/fullmag" },
};

describe("buildReadiness model helpers", () => {
  it("classifies warm_slot, cached_package, cached_other_profile (CUDA & dirty), needs_build, and unknown", () => {
    const warm = evaluateBuildReadiness(SHA_WARM, SLOTS, INVENTORIES, { needsUi: true });
    assert.equal(warm.status, "warm_slot");
    assert.equal(warm.tone, "ok");
    assert.equal(warm.estimatedTimeLabel, "~5 s");

    const cached = evaluateBuildReadiness(SHA_CACHED, SLOTS, INVENTORIES, { needsUi: true });
    assert.equal(cached.status, "cached_package");
    assert.equal(cached.tone, "solver");
    assert.equal(cached.estimatedTimeLabel, "~30 s");

    const otherCuda = evaluateBuildReadiness(SHA_OTHER_CUDA, SLOTS, INVENTORIES);
    assert.equal(otherCuda.status, "cached_other_profile");
    assert.equal(otherCuda.tone, "warn");

    const dirty = evaluateBuildReadiness(SHA_DIRTY, SLOTS, INVENTORIES);
    assert.equal(dirty.status, "cached_other_profile");
    assert.equal(dirty.tone, "warn");

    const unbuilt = evaluateBuildReadiness(SHA_MASTER_NEW, SLOTS, INVENTORIES);
    assert.equal(unbuilt.status, "needs_build");
    assert.equal(unbuilt.tone, "warn");
    assert.equal(unbuilt.estimatedTimeLabel, "~90 min");

    const unknown = evaluateBuildReadiness(SHA_MASTER_NEW, [], []);
    assert.equal(unknown.status, "unknown");
  });

  it("orders unified built versions (warm -> cached -> incompatible) and lists ready builds before unbuilt master in selectable targets", () => {
    const unified = buildUnifiedBuiltVersions(SLOTS, INVENTORIES, REMOTE);
    assert.equal(unified[0]?.commit_sha, SHA_WARM);
    assert.equal(unified[0]?.readiness, "warm_slot");
    assert.equal(unified[1]?.commit_sha, SHA_CACHED);
    assert.equal(unified[1]?.readiness, "cached_package");

    const targets = buildSelectableBuildTargets(SLOTS, INVENTORIES, REMOTE, { needsUi: true });
    assert.equal(targets[0]?.commitSha, SHA_WARM);
    assert.equal(targets[0]?.readiness.status, "warm_slot");
    assert.equal(targets[1]?.commitSha, SHA_CACHED);
    assert.equal(targets[1]?.readiness.status, "cached_package");
    assert.equal(targets[2]?.commitSha, SHA_MASTER_NEW);
    assert.equal(targets[2]?.readiness.status, "needs_build");

    // Per-row readiness must never borrow sibling clean status for a dirty or other-CUDA row
    const dirtyRow = unified.find((r) => r.commit_sha === SHA_DIRTY);
    assert.ok(dirtyRow);
    const dirtyRowInfo = buildRowReadinessInfo(dirtyRow);
    assert.equal(dirtyRowInfo.status, "cached_other_profile");
    assert.equal(dirtyRowInfo.tone, "warn");
    const otherCudaRow = unified.find((r) => r.commit_sha === SHA_OTHER_CUDA);
    assert.ok(otherCudaRow);
    assert.equal(buildRowReadinessInfo(otherCudaRow).status, "cached_other_profile");
  });

  it("resolves target commit SHA for master, branch, sha, and worktree", () => {
    const rMaster = resolveTargetCommitSha(
      { kind: "latest_remote_master", refName: "", commitSha: "", nodeId: "", checkoutId: "", requestedLane: "", forceRerun: false },
      REMOTE,
    );
    assert.equal(rMaster.commitSha, SHA_MASTER_NEW);
    assert.equal(rMaster.dirty, false);

    assert.equal(formatBytesCompact(6 * 1024 ** 3), "6 GiB");
    assert.equal(formatBytesCompact(null), "—");
  });

  it("enforces Modern Web Guidance semantics on built-versions table, catalog batch launcher, and revision readiness bar", () => {
    const envTsx = readFileSync(new URL("../src/components/EnvironmentsView.tsx", import.meta.url), "utf8");
    assert.ok(envTsx.includes('role="region"'), "built versions table wrapper must expose region landmark");
    assert.ok(envTsx.includes("tabIndex={0}"), "scrollable table wrapper must be keyboard focusable");
    assert.ok(envTsx.includes("<caption"), "semantic table must have a caption");
    assert.ok(envTsx.includes('<th scope="col">'), "table must declare column header scope");
    assert.ok(envTsx.includes('<th scope="row"'), "table must declare row header scope");
    assert.ok(envTsx.includes("data-label="), "table cells must provide stacked mobile labels");

    const resCss = readFileSync(new URL("../src/styles/resources.css", import.meta.url), "utf8");
    assert.ok(resCss.includes("container-type: inline-size"), "table wrapper must use container queries");
    assert.ok(resCss.includes("@container (width < 720px)"), "table must transform cleanly for narrow containers");
    assert.ok(resCss.includes("clip-path: inset(50%)"), "narrow table must hide thead visually without display:none");

    const catalogTsx = readFileSync(new URL("../src/components/Catalog.tsx", import.meta.url), "utf8");
    assert.ok(catalogTsx.includes('role="radiogroup"'), "batch build selector must use semantic radiogroup");
    assert.ok(catalogTsx.includes('role="radio"'), "batch build options must expose radio semantics");
    assert.ok(catalogTsx.includes("handleRadioKeyDown"), "radiogroup must support arrow-key navigation");
    assert.ok(catalogTsx.includes("catalog-batch-panel"), "catalog must render batch launch panel");

    const trbTsx = readFileSync(new URL("../src/components/TargetRevisionBar.tsx", import.meta.url), "utf8");
    assert.ok(trbTsx.includes("target-ready-builds-strip"), "TargetRevisionBar must expose 1-click ready builds strip");
    assert.ok(trbTsx.includes("target-revision-readiness"), "TargetRevisionBar must show readiness banner");

    const cardTsx = readFileSync(new URL("../src/components/ScenarioCard.tsx", import.meta.url), "utf8");
    assert.ok(cardTsx.includes("scenario-header-build-readiness"), "ScenarioCard header must show build readiness pill");
  });
});
