import type {
  BuiltPackageRecord,
  NodeBuildInventorySnapshot,
  ProvisionerCheckoutInfo,
  ProvisionSlotRecord,
  TargetRefKind,
} from "@testlab/contracts";
import type { RemoteStatusResponse } from "../api/client";
import type { TargetRevisionSelection } from "./v2Helpers";

const COMMIT_SHA_RE = /^[0-9a-f]{40}$/i;

function isValidCommitSha(value: string | null | undefined): boolean {
  return typeof value === "string" && COMMIT_SHA_RE.test(value.trim());
}

function shortSha(value: string | null | undefined): string {
  const clean = typeof value === "string" ? value.trim() : "";
  return clean.length >= 8 ? clean.slice(0, 8) : clean;
}

export type BuildReadinessStatus =
  | "warm_slot"
  | "cached_package"
  | "cached_other_profile"
  | "needs_build"
  | "unknown";

export interface BuildReadinessInfo {
  readonly status: BuildReadinessStatus;
  readonly tone: "ok" | "solver" | "warn" | "neutral";
  readonly shortLabel: string;
  readonly detailLabel: string;
  readonly estimatedTimeLabel: string;
  readonly commitSha: string | null;
  readonly nodeId: string | null;
  readonly slotId: string | null;
  readonly frontendReady: boolean;
  readonly cudaArchitectures: string | null;
  readonly sizeBytes: number | null;
}

export interface UnifiedBuiltVersionRow {
  readonly key: string;
  readonly node_id: string;
  readonly commit_sha: string;
  readonly commit_title: string | null;
  readonly commit_date: string | null;
  readonly matched_refs: readonly string[];
  readonly readiness: "warm_slot" | "cached_package" | "cached_other_profile";
  readonly slot_ids: readonly string[];
  readonly warm_idle_slot_id: string | null;
  readonly frontend_ready: boolean;
  readonly build_mode: string | null;
  readonly cuda_architectures: string | null;
  readonly active_cuda_architectures: string | null;
  readonly compatible_with_node: boolean;
  readonly source_dirty: boolean;
  readonly size_bytes: number | null;
  readonly built_at: string | null;
  readonly package_key: string | null;
}

export interface SelectableBuildTargetOption {
  readonly id: string;
  readonly label: string;
  readonly subtitle: string | null;
  readonly commitSha: string;
  readonly targetRefKind: TargetRefKind;
  readonly refName?: string;
  readonly readiness: BuildReadinessInfo;
  readonly sizeBytes: number | null;
  readonly builtAt: string | null;
}

export function formatBytesCompact(bytes: number | null | undefined): string {
  if (typeof bytes !== "number" || !Number.isFinite(bytes) || bytes < 0) return "—";
  if (bytes >= 1024 ** 3) {
    const gib = bytes / 1024 ** 3;
    return `${gib.toLocaleString("pl-PL", { maximumFractionDigits: gib >= 100 ? 0 : 1 })} GiB`;
  }
  if (bytes >= 1024 ** 2) {
    const mib = bytes / 1024 ** 2;
    return `${mib.toLocaleString("pl-PL", { maximumFractionDigits: 1 })} MiB`;
  }
  if (bytes >= 1024) {
    return `${Math.round(bytes / 1024)} KiB`;
  }
  return `${Math.trunc(bytes)} B`;
}

/**
 * Computes readiness specifically for one row in the built-versions table so a dirty or
 * other-CUDA row on the same commit SHA never borrows the green badge from a sibling clean build.
 */
export function buildRowReadinessInfo(row: UnifiedBuiltVersionRow): BuildReadinessInfo {
  if (row.readiness === "warm_slot") {
    const slotLabel = row.slot_ids[0] ?? "slot";
    return {
      status: "warm_slot",
      tone: "ok",
      shortLabel: "Rozgrzany slot",
      detailLabel: `Gotowy w rozgrzanym slocie ${slotLabel} (${row.node_id})${row.frontend_ready ? " wraz z UI" : ""}.`,
      estimatedTimeLabel: "~5 s",
      commitSha: row.commit_sha,
      nodeId: row.node_id,
      slotId: row.slot_ids[0] ?? null,
      frontendReady: row.frontend_ready,
      cudaArchitectures: row.cuda_architectures,
      sizeBytes: row.size_bytes,
    };
  }
  if (row.readiness === "cached_package") {
    return {
      status: "cached_package",
      tone: "solver",
      shortLabel: "Zbudowany w cache",
      detailLabel: `Zbudowany pakiet w pamięci podręcznej na stacji ${row.node_id} — szybkie uruchomienie bez pełnej kompilacji.`,
      estimatedTimeLabel: "~30 s",
      commitSha: row.commit_sha,
      nodeId: row.node_id,
      slotId: null,
      frontendReady: false,
      cudaArchitectures: row.cuda_architectures,
      sizeBytes: row.size_bytes,
    };
  }
  const detail = row.source_dirty
    ? `Pakiet na stacji ${row.node_id} pochodzi z brudnego drzewa roboczego (dirty) — czyste uruchomienie wymaga przebudowy.`
    : `Pakiet zbudowano dla profilu CUDA ${row.cuda_architectures ?? "innego"}, a stacja ${row.node_id} używa ${row.active_cuda_architectures ?? "innego"} — wymaga przebudowy.`;
  return {
    status: "cached_other_profile",
    tone: "warn",
    shortLabel: row.source_dirty ? "Brudny (dirty)" : "Inny profil CUDA",
    detailLabel: detail,
    estimatedTimeLabel: "~90 min",
    commitSha: row.commit_sha,
    nodeId: row.node_id,
    slotId: null,
    frontendReady: false,
    cudaArchitectures: row.cuda_architectures,
    sizeBytes: row.size_bytes,
  };
}

export function resolveTargetCommitSha(
  targetRevision: TargetRevisionSelection,
  remoteStatus: RemoteStatusResponse | null,
  checkouts: readonly ProvisionerCheckoutInfo[] = [],
): { commitSha: string | null; dirty: boolean; nodeId: string | null } {
  if (targetRevision.kind === "latest_remote_master") {
    const sha = remoteStatus?.master?.commit_sha?.trim().toLowerCase() ?? null;
    return { commitSha: sha && isValidCommitSha(sha) ? sha : null, dirty: false, nodeId: null };
  }
  if (targetRevision.kind === "commit_sha") {
    const sha = targetRevision.commitSha.trim().toLowerCase();
    return { commitSha: isValidCommitSha(sha) ? sha : null, dirty: false, nodeId: null };
  }
  if (targetRevision.kind === "branch") {
    const name = targetRevision.refName.trim();
    if (!name) return { commitSha: null, dirty: false, nodeId: null };
    const matched =
      remoteStatus?.branches.find((b) => b.ref_name === name) ??
      remoteStatus?.prs.find((p) => p.ref_name === name) ??
      (name === "master" ? remoteStatus?.master : null);
    const sha = matched?.commit_sha?.trim().toLowerCase() ?? null;
    return { commitSha: sha && isValidCommitSha(sha) ? sha : null, dirty: false, nodeId: null };
  }
  const co = checkouts.find(
    (c) =>
      c.checkout_id === targetRevision.checkoutId &&
      (!targetRevision.nodeId || (c.node_id ?? "") === targetRevision.nodeId),
  );
  const sha = co?.commit_sha?.trim().toLowerCase() ?? null;
  return {
    commitSha: sha && isValidCommitSha(sha) ? sha : null,
    dirty: Boolean(co?.dirty),
    nodeId: co?.node_id ?? (targetRevision.nodeId || null),
  };
}

export function evaluateBuildReadiness(
  commitSha: string | null | undefined,
  slots: readonly ProvisionSlotRecord[] = [],
  inventories: readonly NodeBuildInventorySnapshot[] = [],
  options: { readonly needsUi?: boolean; readonly nodeId?: string | null; readonly dirty?: boolean } = {},
): BuildReadinessInfo {
  const normalizedSha =
    typeof commitSha === "string" && isValidCommitSha(commitSha.trim())
      ? commitSha.trim().toLowerCase()
      : null;

  if (options.dirty) {
    return {
      status: "unknown",
      tone: "warn",
      shortLabel: "Lokalne zmiany (worktree)",
      detailLabel: "Kopia robocza zawiera niezatwierdzone zmiany — użyje lokalnego buildu worktree.",
      estimatedTimeLabel: "lokalnie",
      commitSha: normalizedSha,
      nodeId: options.nodeId ?? null,
      slotId: null,
      frontendReady: false,
      cudaArchitectures: null,
      sizeBytes: null,
    };
  }

  if (!normalizedSha) {
    return {
      status: "unknown",
      tone: "neutral",
      shortLabel: "Brak SHA",
      detailLabel: "Zsynchronizuj repozytorium lub wybierz konkretny commit, aby sprawdzić gotowość buildu.",
      estimatedTimeLabel: "—",
      commitSha: null,
      nodeId: null,
      slotId: null,
      frontendReady: false,
      cudaArchitectures: null,
      sizeBytes: null,
    };
  }

  const filterNode = options.nodeId?.trim() || null;
  const scopedSlots = filterNode ? slots.filter((s) => s.node_id === filterNode) : slots;
  const scopedInvs = filterNode ? inventories.filter((i) => i.node_id === filterNode) : inventories;

  // 1. Warm or leased live slot matching commitSha
  const matchingSlots = scopedSlots
    .filter(
      (s) =>
        (s.state === "warm_idle" || s.state === "leased") &&
        typeof s.current_commit_sha === "string" &&
        s.current_commit_sha.trim().toLowerCase() === normalizedSha,
    )
    .sort((a, b) => {
      if (options.needsUi && a.frontend_ready !== b.frontend_ready) {
        return a.frontend_ready ? -1 : 1;
      }
      if (a.state !== b.state) return a.state === "warm_idle" ? -1 : 1;
      return a.slot_id.localeCompare(b.slot_id);
    });

  const bestSlot = matchingSlots[0];
  if (bestSlot) {
    const needsFrontendPromote = Boolean(options.needsUi && !bestSlot.frontend_ready);
    const matchingPkg = scopedInvs
      .filter((inv) => inv.node_id === bestSlot.node_id)
      .flatMap((inv) => inv.packages)
      .find((p) => p.commit_sha.toLowerCase() === normalizedSha);
    return {
      status: "warm_slot",
      tone: "ok",
      shortLabel: needsFrontendPromote
        ? `Rozgrzany · ${bestSlot.slot_id} (bez UI)`
        : `Rozgrzany · ${bestSlot.slot_id}`,
      detailLabel: needsFrontendPromote
        ? `Slot ${bestSlot.slot_id} na stacji ${bestSlot.node_id} ma gotowy backend — dogrzanie frontendu potrwa ~20 s.`
        : `Slot ${bestSlot.slot_id} na stacji ${bestSlot.node_id} jest gotowy${bestSlot.frontend_ready ? " z interfejsem UI" : ""} — start w ~5 s.`,
      estimatedTimeLabel: needsFrontendPromote ? "~20 s" : "~5 s",
      commitSha: normalizedSha,
      nodeId: bestSlot.node_id,
      slotId: bestSlot.slot_id,
      frontendReady: bestSlot.frontend_ready,
      cudaArchitectures: matchingPkg?.cuda_architectures ?? null,
      sizeBytes: matchingPkg?.size_bytes ?? null,
    };
  }

  // 2. Clean compatible cached package in fullmag-shared-packages-v1
  const allPackages: Array<{ inv: NodeBuildInventorySnapshot; pkg: BuiltPackageRecord }> = [];
  for (const inv of scopedInvs) {
    for (const pkg of inv.packages) {
      if (pkg.commit_sha.trim().toLowerCase() === normalizedSha) {
        allPackages.push({ inv, pkg });
      }
    }
  }
  const compatiblePkg = allPackages.find(({ pkg }) => pkg.compatible_with_node && !pkg.source_dirty);
  if (compatiblePkg) {
    const { inv, pkg } = compatiblePkg;
    return {
      status: "cached_package",
      tone: "solver",
      shortLabel: "Zbudowany w cache",
      detailLabel: `Gotowy pakiet backendu (${formatBytesCompact(pkg.size_bytes)}${pkg.cuda_architectures ? `, CUDA ${pkg.cuda_architectures}` : ""}) na stacji ${inv.node_id} — szybki start przez hardlinki (~30 s, bez kompilacji).`,
      estimatedTimeLabel: "~30 s",
      commitSha: normalizedSha,
      nodeId: inv.node_id,
      slotId: null,
      frontendReady: false,
      cudaArchitectures: pkg.cuda_architectures,
      sizeBytes: pkg.size_bytes,
    };
  }

  // 3. Cached package exists for SHA, but dirty or different CUDA profile
  const incompatiblePkg = allPackages[0];
  if (incompatiblePkg) {
    const { inv, pkg } = incompatiblePkg;
    const reason = pkg.source_dirty
      ? "pakiet pochodzi z kopii z lokalnymi zmianami (dirty)"
      : `zbudowany dla CUDA ${pkg.cuda_architectures ?? "?"}, a stacja ${inv.node_id} używa ${inv.active_cuda_architectures ?? "?"}`;
    return {
      status: "cached_other_profile",
      tone: "warn",
      shortLabel: pkg.source_dirty ? "Pakiet dirty · wymaga buildu" : "Inny profil CUDA · wymaga buildu",
      detailLabel: `Dla ${shortSha(normalizedSha)} istnieje pakiet w cache, ale ${reason} — wymagany pełny build (~90 min).`,
      estimatedTimeLabel: "~90 min",
      commitSha: normalizedSha,
      nodeId: inv.node_id,
      slotId: null,
      frontendReady: false,
      cudaArchitectures: pkg.cuda_architectures,
      sizeBytes: pkg.size_bytes,
    };
  }

  // 4. Station inventory known, commit not built
  if (scopedInvs.length > 0 || scopedSlots.length > 0) {
    const firstNode = scopedInvs[0]?.node_id ?? scopedSlots[0]?.node_id ?? null;
    return {
      status: "needs_build",
      tone: "warn",
      shortLabel: "Wymaga zbudowania",
      detailLabel: `Commit ${shortSha(normalizedSha)} nie jest jeszcze zbudowany${firstNode ? ` na stacji ${firstNode}` : ""} — wymagana kompilacja backendu (~90 min).`,
      estimatedTimeLabel: "~90 min",
      commitSha: normalizedSha,
      nodeId: firstNode,
      slotId: null,
      frontendReady: false,
      cudaArchitectures: scopedInvs[0]?.active_cuda_architectures ?? null,
      sizeBytes: null,
    };
  }

  return {
    status: "unknown",
    tone: "neutral",
    shortLabel: "Brak danych stacji",
    detailLabel: "Stacja wykonawcza nie przesłała jeszcze inwentarza zbudowanych wersji.",
    estimatedTimeLabel: "—",
    commitSha: normalizedSha,
    nodeId: null,
    slotId: null,
    frontendReady: false,
    cudaArchitectures: null,
    sizeBytes: null,
  };
}

function collectRefsByCommit(remoteStatus: RemoteStatusResponse | null): Map<string, string[]> {
  const map = new Map<string, string[]>();
  const add = (sha: string | null | undefined, label: string) => {
    if (!sha || !isValidCommitSha(sha)) return;
    const key = sha.toLowerCase();
    const list = map.get(key) ?? [];
    if (!list.includes(label)) list.push(label);
    map.set(key, list);
  };
  if (remoteStatus?.master) add(remoteStatus.master.commit_sha, "origin/master");
  for (const b of remoteStatus?.branches ?? []) {
    add(b.commit_sha, b.ref_name === "master" ? "origin/master" : b.ref_name);
  }
  for (const pr of remoteStatus?.prs ?? []) {
    add(pr.commit_sha, pr.pr_number ? `PR #${pr.pr_number}` : pr.ref_name);
  }
  return map;
}

/**
 * Builds deduplicated rows of all built versions across warm slots + shared-packages cache,
 * sorted with live warm slots first, then compatible cached builds newest-first.
 */
export function buildUnifiedBuiltVersions(
  slots: readonly ProvisionSlotRecord[] = [],
  inventories: readonly NodeBuildInventorySnapshot[] = [],
  remoteStatus: RemoteStatusResponse | null = null,
): UnifiedBuiltVersionRow[] {
  const refsBySha = collectRefsByCommit(remoteStatus);
  const invByNode = new Map(inventories.map((inv) => [inv.node_id, inv]));
  const rowsByKey = new Map<string, UnifiedBuiltVersionRow>();

  // First add packages from fullmag-shared-packages-v1
  for (const inv of inventories) {
    for (const pkg of inv.packages) {
      const sha = pkg.commit_sha.toLowerCase();
      const dedupKey = `${inv.node_id}:${sha}:${pkg.cuda_architectures ?? ""}:${pkg.source_dirty ? "dirty" : "clean"}`;
      const existing = rowsByKey.get(dedupKey);
      if (existing && existing.built_at && Date.parse(existing.built_at) >= Date.parse(pkg.built_at)) {
        continue;
      }
      rowsByKey.set(dedupKey, {
        key: dedupKey,
        node_id: inv.node_id,
        commit_sha: sha,
        commit_title: pkg.commit_title,
        commit_date: pkg.commit_date,
        matched_refs: refsBySha.get(sha) ?? [],
        readiness: pkg.compatible_with_node && !pkg.source_dirty ? "cached_package" : "cached_other_profile",
        slot_ids: [],
        warm_idle_slot_id: null,
        frontend_ready: false,
        build_mode: pkg.build_mode,
        cuda_architectures: pkg.cuda_architectures,
        active_cuda_architectures: inv.active_cuda_architectures,
        compatible_with_node: pkg.compatible_with_node && !pkg.source_dirty,
        source_dirty: pkg.source_dirty,
        size_bytes: pkg.size_bytes,
        built_at: pkg.built_at,
        package_key: pkg.package_key,
      });
    }
  }

  // Merge active warm/leased slots
  for (const slot of slots) {
    if ((slot.state !== "warm_idle" && slot.state !== "leased") || !slot.current_commit_sha) continue;
    const sha = slot.current_commit_sha.toLowerCase();
    const inv = invByNode.get(slot.node_id);
    // Find an existing compatible package row on the same node+sha, or create a slot-only row
    let matchedKey: string | null = null;
    for (const [k, row] of rowsByKey.entries()) {
      if (row.node_id === slot.node_id && row.commit_sha === sha && row.compatible_with_node) {
        matchedKey = k;
        break;
      }
    }
    if (matchedKey) {
      const prev = rowsByKey.get(matchedKey)!;
      rowsByKey.set(matchedKey, {
        ...prev,
        readiness: "warm_slot",
        slot_ids: prev.slot_ids.includes(slot.slot_id) ? prev.slot_ids : [...prev.slot_ids, slot.slot_id],
        warm_idle_slot_id:
          prev.warm_idle_slot_id ?? (slot.state === "warm_idle" ? slot.slot_id : null),
        frontend_ready: prev.frontend_ready || slot.frontend_ready,
      });
    } else {
      const slotKey = `${slot.node_id}:${sha}:slot`;
      const prev = rowsByKey.get(slotKey);
      rowsByKey.set(slotKey, {
        key: slotKey,
        node_id: slot.node_id,
        commit_sha: sha,
        commit_title:
          prev?.commit_title ??
          (remoteStatus?.master?.commit_sha.toLowerCase() === sha ? remoteStatus.master.commit_title : null),
        commit_date: prev?.commit_date ?? null,
        matched_refs: refsBySha.get(sha) ?? [],
        readiness: "warm_slot",
        slot_ids: prev
          ? prev.slot_ids.includes(slot.slot_id)
            ? prev.slot_ids
            : [...prev.slot_ids, slot.slot_id]
          : [slot.slot_id],
        warm_idle_slot_id:
          prev?.warm_idle_slot_id ?? (slot.state === "warm_idle" ? slot.slot_id : null),
        frontend_ready: Boolean(prev?.frontend_ready || slot.frontend_ready),
        build_mode: "cuda-fem-gpu",
        cuda_architectures: inv?.active_cuda_architectures ?? null,
        active_cuda_architectures: inv?.active_cuda_architectures ?? null,
        compatible_with_node: true,
        source_dirty: false,
        size_bytes: prev?.size_bytes ?? null,
        built_at: prev?.built_at ?? slot.updated_at,
        package_key: prev?.package_key ?? null,
      });
    }
  }

  const rank = (r: UnifiedBuiltVersionRow["readiness"]): number =>
    r === "warm_slot" ? 0 : r === "cached_package" ? 1 : 2;

  return Array.from(rowsByKey.values()).sort((a, b) => {
    const rd = rank(a.readiness) - rank(b.readiness);
    if (rd !== 0) return rd;
    return Date.parse(b.built_at ?? "1970-01-01T00:00:00Z") - Date.parse(a.built_at ?? "1970-01-01T00:00:00Z");
  });
}

/**
 * Builds the color-coded list of selectable build targets for Batch Launch and Quick Picker:
 * ready built versions first (warm slots -> compatible cached builds), followed by
 * `origin/master` and active branches/PRs (marked as needs_build when not built yet).
 */
export function buildSelectableBuildTargets(
  slots: readonly ProvisionSlotRecord[] = [],
  inventories: readonly NodeBuildInventorySnapshot[] = [],
  remoteStatus: RemoteStatusResponse | null = null,
  options: { readonly needsUi?: boolean } = {},
): SelectableBuildTargetOption[] {
  const seenShas = new Set<string>();
  const out: SelectableBuildTargetOption[] = [];

  // 1. All ready (warm or compatible cached) built versions first
  const unified = buildUnifiedBuiltVersions(slots, inventories, remoteStatus);
  for (const row of unified) {
    if (row.readiness === "cached_other_profile") continue;
    if (seenShas.has(row.commit_sha)) continue;
    seenShas.add(row.commit_sha);
    const readiness = evaluateBuildReadiness(row.commit_sha, slots, inventories, {
      needsUi: options.needsUi,
    });
    const refPrefix = row.matched_refs.length > 0 ? `${row.matched_refs[0]} · ` : "";
    out.push({
      id: `sha:${row.commit_sha}`,
      label: `${refPrefix}${shortSha(row.commit_sha)}`,
      subtitle: row.commit_title,
      commitSha: row.commit_sha,
      targetRefKind: "commit_sha",
      readiness,
      sizeBytes: row.size_bytes,
      builtAt: row.built_at,
    });
  }

  // 2. Latest origin/master (even if needs_build)
  const masterSha = remoteStatus?.master?.commit_sha?.trim().toLowerCase() ?? "";
  if (isValidCommitSha(masterSha) && !seenShas.has(masterSha)) {
    seenShas.add(masterSha);
    out.push({
      id: `master:${masterSha}`,
      label: `origin/master · ${shortSha(masterSha)}`,
      subtitle: remoteStatus?.master?.commit_title ?? null,
      commitSha: masterSha,
      targetRefKind: "latest_remote_master",
      refName: "master",
      readiness: evaluateBuildReadiness(masterSha, slots, inventories, { needsUi: options.needsUi }),
      sizeBytes: null,
      builtAt: remoteStatus?.master?.commit_date ?? null,
    });
  }

  // 3. Up to 6 additional remote PRs / branches so users can pick them directly with readiness color
  const extraRefs = [
    ...(remoteStatus?.prs ?? []).map((pr) => ({
      label: pr.pr_number ? `PR #${pr.pr_number} · ${pr.ref_name}` : pr.ref_name,
      refName: pr.ref_name,
      sha: pr.commit_sha,
      title: pr.commit_title ?? null,
      date: pr.commit_date ?? null,
    })),
    ...(remoteStatus?.branches ?? [])
      .filter((b) => b.ref_name !== "master")
      .map((b) => ({
        label: b.ref_name,
        refName: b.ref_name,
        sha: b.commit_sha,
        title: b.commit_title ?? null,
        date: b.commit_date ?? null,
      })),
  ];

  let addedExtra = 0;
  for (const ref of extraRefs) {
    if (addedExtra >= 6) break;
    const sha = ref.sha.trim().toLowerCase();
    if (!isValidCommitSha(sha) || seenShas.has(sha)) continue;
    seenShas.add(sha);
    addedExtra += 1;
    out.push({
      id: `branch:${ref.refName}:${sha}`,
      label: `${ref.label} · ${shortSha(sha)}`,
      subtitle: ref.title,
      commitSha: sha,
      targetRefKind: "branch",
      refName: ref.refName,
      readiness: evaluateBuildReadiness(sha, slots, inventories, { needsUi: options.needsUi }),
      sizeBytes: null,
      builtAt: ref.date,
    });
  }

  return out;
}
