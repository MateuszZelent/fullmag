import { createHash } from "node:crypto";
import {
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

export const DEPS_CACHE_SCHEMA = "fullmagvalid-hub-deps-v1";
export const DEPS_READY_FILENAME = ".deps-ready.json";
export const RELEASE_DEPS_STAMP_FILENAME = ".hub-deps-hash";
const SKIPPED_SHARED_ENTRIES = new Set(["@testlab", ".vite", ".vite-temp"]);
const LOCK_HASH_RE = /^[a-f0-9]{16}$/;
const STALE_TMP_OR_SEED_RE = /^[a-f0-9]{16}\.(?:tmp|seed-)/;
const RETRYABLE_RENAME_CODES = new Set(["EPERM", "EBUSY", "EACCES"]);
const SLEEP_BUFFER = new Int32Array(new SharedArrayBuffer(4));

function sleepSync(ms) {
  Atomics.wait(SLEEP_BUFFER, 0, 0, ms);
}

function pathExistsAny(targetPath) {
  try {
    lstatSync(targetPath);
    return true;
  } catch {
    return false;
  }
}

function safeRmSync(targetPath) {
  rmSync(targetPath, { recursive: true, force: true, maxRetries: 5 });
}

function renameWithRetry(src, dst, retries = 8) {
  let delayMs = 40;
  for (let attempt = 0; attempt <= retries; attempt += 1) {
    try {
      renameSync(src, dst);
      return;
    } catch (err) {
      const code = err && typeof err === "object" ? err.code : "";
      if (!RETRYABLE_RENAME_CODES.has(code) || attempt === retries) {
        throw err;
      }
      sleepSync(delayMs);
      delayMs = Math.min(delayMs * 2, 500);
    }
  }
}

function canonicalizeForCompare(filePath) {
  let resolved;
  try {
    resolved = realpathSync.native(filePath);
  } catch {
    resolved = resolve(filePath);
  }
  return process.platform === "win32" ? resolved.toLowerCase() : resolved;
}

function readJsonFile(filePath) {
  return JSON.parse(readFileSync(filePath, "utf8"));
}

function readJsonSafe(filePath) {
  if (!existsSync(filePath)) return null;
  try {
    return JSON.parse(readFileSync(filePath, "utf8").replace(/^\uFEFF/, ""));
  } catch {
    return null;
  }
}

function resolveWorkspacePaths(appDir) {
  const root = realpathSync.native(appDir);
  const pkg = readJsonFile(join(root, "package.json"));
  const workspaces = Array.isArray(pkg.workspaces) ? [...pkg.workspaces].map(String).sort() : [];
  const entries = [];
  for (const ws of workspaces) {
    const abs = resolve(root, ws);
    const rel = relative(root, abs);
    if (!rel || rel.startsWith("..") || isAbsolute(rel)) {
      throw new Error(`Invalid workspace path outside root: ${ws}`);
    }
    const wsPkgPath = join(abs, "package.json");
    if (!existsSync(wsPkgPath)) {
      throw new Error(`Missing workspace manifest: ${wsPkgPath}`);
    }
    const wsPkg = readJsonFile(wsPkgPath);
    const name = String(wsPkg.name ?? "");
    if (!/^@testlab\/[a-z0-9-]+$/.test(name)) {
      throw new Error(`Invalid workspace package name: ${name}`);
    }
    entries.push({ workspace: ws, name, sourceDir: abs, manifestPath: wsPkgPath });
  }
  return entries;
}

function currentNodeMajor() {
  return String(process.versions.node.split(".")[0] ?? "0");
}

function junctionType() {
  return process.platform === "win32" ? "junction" : "dir";
}

/**
 * Computes a deterministic 16-hex-char fingerprint for all third-party npm dependencies
 * required to build and run the Windows Hub. Changes whenever package-lock.json, root
 * package.json, any workspace package.json, Node major version, platform, or arch changes.
 */
export function computeDepsLockHash(appDir) {
  const root = realpathSync.native(appDir);
  const rootPkgPath = join(root, "package.json");
  const lockPath = join(root, "package-lock.json");
  if (!existsSync(rootPkgPath) || !existsSync(lockPath)) {
    throw new Error(`Expected package.json and package-lock.json in ${root}`);
  }
  const workspaces = resolveWorkspacePaths(root);
  const hash = createHash("sha256");
  hash.update(`${DEPS_CACHE_SCHEMA}\0`);
  hash.update(`node-major:${currentNodeMajor()}\0`);
  hash.update(`platform:${process.platform}\0`);
  hash.update(`arch:${process.arch}\0`);
  hash.update("root:package.json\0");
  hash.update(readFileSync(rootPkgPath));
  hash.update("\0root:package-lock.json\0");
  hash.update(readFileSync(lockPath));
  for (const ws of workspaces) {
    hash.update(`\0ws:${ws.workspace}\0`);
    hash.update(readFileSync(ws.manifestPath));
  }
  return hash.digest("hex").slice(0, 16);
}

/**
 * Verifies that `<depsRoot>/<lockHash>` is a complete, validated, immutable third-party
 * node_modules tree (real directory, ready stamp matches, contains .bin, and has no @testlab).
 */
export function isValidDepsCacheEntry(entryDir, expectedLockHash) {
  if (!entryDir || !expectedLockHash || !LOCK_HASH_RE.test(expectedLockHash)) {
    return false;
  }
  try {
    const entryStat = lstatSync(entryDir);
    if (entryStat.isSymbolicLink() || !entryStat.isDirectory()) {
      return false;
    }
    const stamp = readJsonSafe(join(entryDir, DEPS_READY_FILENAME));
    if (
      !stamp ||
      stamp.schema !== DEPS_CACHE_SCHEMA ||
      stamp.lock_hash !== expectedLockHash ||
      stamp.node_major !== currentNodeMajor() ||
      stamp.platform !== process.platform ||
      stamp.arch !== process.arch
    ) {
      return false;
    }
    const nm = join(entryDir, "node_modules");
    const nmStat = lstatSync(nm);
    if (nmStat.isSymbolicLink() || !nmStat.isDirectory()) {
      return false;
    }
    if (!existsSync(join(nm, ".bin"))) {
      return false;
    }
    if (pathExistsAny(join(nm, "@testlab"))) {
      return false;
    }
    return true;
  } catch {
    return false;
  }
}

/**
 * Copies ONLY package.json, package-lock.json, and workspace package.json manifests from
 * `stageDir` into a fresh `tmpCacheDir` so `npm ci` runs strictly to populate third-party
 * dependencies without copying source or dist files.
 */
export function stageDepsManifests(stageDir, tmpCacheDir) {
  const root = realpathSync.native(stageDir);
  const workspaces = resolveWorkspacePaths(root);
  safeRmSync(tmpCacheDir);
  mkdirSync(tmpCacheDir, { recursive: true });
  copyFileSync(join(root, "package.json"), join(tmpCacheDir, "package.json"));
  copyFileSync(join(root, "package-lock.json"), join(tmpCacheDir, "package-lock.json"));
  for (const ws of workspaces) {
    const dst = join(tmpCacheDir, ws.workspace, "package.json");
    mkdirSync(dirname(dst), { recursive: true });
    copyFileSync(ws.manifestPath, dst);
  }
  return { stagedWorkspaces: workspaces.length };
}

function stripNonSharedEntries(nodeModulesDir) {
  for (const name of SKIPPED_SHARED_ENTRIES) {
    safeRmSync(join(nodeModulesDir, name));
  }
}

function assertNoNestedWorkspaceNodeModules(tmpCacheDir) {
  if (!existsSync(join(tmpCacheDir, "package.json"))) return;
  const workspaces = resolveWorkspacePaths(tmpCacheDir);
  for (const ws of workspaces) {
    const nestedNm = join(ws.sourceDir, "node_modules");
    if (pathExistsAny(nestedNm)) {
      const entries = readdirSync(nestedNm).filter((name) => !name.startsWith("."));
      if (entries.length > 0) {
        throw new Error(
          `Workspace '${ws.workspace}' contains non-hoisted nested node_modules (${entries.slice(0, 5).join(", ")}); shared root deps cache cannot represent nested workspace installs.`,
        );
      }
    }
  }
}

/**
 * Strips release-private entries (`@testlab`, `.vite*`) from `tmpCacheDir/node_modules`,
 * writes `.deps-ready.json`, and atomically publishes `tmpCacheDir` to `<depsRoot>/<lockHash>`.
 */
export function finalizeDepsCacheEntry(tmpCacheDir, depsRoot, expectedLockHash) {
  if (!LOCK_HASH_RE.test(expectedLockHash)) {
    throw new Error(`Invalid lock hash: ${expectedLockHash}`);
  }
  const nm = join(tmpCacheDir, "node_modules");
  if (!existsSync(nm) || !existsSync(join(nm, ".bin"))) {
    throw new Error(`Incomplete node_modules in ${tmpCacheDir}`);
  }
  assertNoNestedWorkspaceNodeModules(tmpCacheDir);
  stripNonSharedEntries(nm);
  const ready = {
    schema: DEPS_CACHE_SCHEMA,
    lock_hash: expectedLockHash,
    node_major: currentNodeMajor(),
    node_version: process.versions.node,
    platform: process.platform,
    arch: process.arch,
    created_at: new Date().toISOString(),
  };
  writeFileSync(join(tmpCacheDir, DEPS_READY_FILENAME), `${JSON.stringify(ready, null, 2)}\n`, "utf8");

  mkdirSync(depsRoot, { recursive: true });
  const finalDir = join(depsRoot, expectedLockHash);
  if (isValidDepsCacheEntry(finalDir, expectedLockHash)) {
    safeRmSync(tmpCacheDir);
    return { cacheDir: finalDir, alreadyPresent: true };
  }
  safeRmSync(finalDir);
  renameWithRetry(tmpCacheDir, finalDir);
  return { cacheDir: finalDir, alreadyPresent: false };
}

function linkThirdPartyEntries(targetNodeModules, cacheNodeModules) {
  let linkedDirs = 0;
  let copiedFiles = 0;
  const linkKind = junctionType();
  for (const entry of readdirSync(cacheNodeModules, { withFileTypes: true })) {
    if (SKIPPED_SHARED_ENTRIES.has(entry.name)) continue;
    const src = join(cacheNodeModules, entry.name);
    const dst = join(targetNodeModules, entry.name);
    const st = lstatSync(src);
    if (st.isDirectory()) {
      symlinkSync(src, dst, linkKind);
      linkedDirs += 1;
    } else if (st.isFile()) {
      copyFileSync(src, dst);
      copiedFiles += 1;
    }
  }
  return { linkedDirs, copiedFiles };
}

/**
 * Links `stageDir/node_modules` to an immutable `<depsRoot>/<lockHash>/node_modules` entry using
 * top-level directory junctions (~54 junctions, <0.1s) while keeping `node_modules/@testlab/*`
 * strictly release-local workspace junctions pointing inside `stageDir` (so `tsc`, `vite`, and
 * `prepare-hub.mjs` work identically to a fresh `npm ci`).
 */
export function linkReleaseNodeModules(stageDir, cacheEntryDir, expectedLockHash, options = {}) {
  const allowAnyBasename = options.allowAnyBasename === true;
  if (!allowAnyBasename && basename(stageDir).toLowerCase() !== "app-next") {
    throw new Error(`Expected an app-next directory, got ${stageDir}`);
  }
  if (!pathExistsAny(stageDir) || lstatSync(stageDir).isSymbolicLink() || !lstatSync(stageDir).isDirectory()) {
    throw new Error(`Expected a real release directory, not a link: ${stageDir}`);
  }
  if (!isValidDepsCacheEntry(cacheEntryDir, expectedLockHash)) {
    throw new Error(`Invalid or incomplete deps cache entry: ${cacheEntryDir}`);
  }

  const root = realpathSync.native(stageDir);
  const cacheRoot = realpathSync.native(cacheEntryDir);
  const cacheNm = join(cacheRoot, "node_modules");
  const workspaces = resolveWorkspacePaths(root);
  const targetNm = join(root, "node_modules");

  safeRmSync(targetNm);
  mkdirSync(targetNm, { recursive: true });
  const { linkedDirs, copiedFiles } = linkThirdPartyEntries(targetNm, cacheNm);

  let workspaceLinks = 0;
  if (!options.omitTestlabDir) {
    const testlabScopeDir = join(targetNm, "@testlab");
    mkdirSync(testlabScopeDir, { recursive: true });
    const linkKind = junctionType();
    if (!options.skipWorkspaceLinks) {
      for (const ws of workspaces) {
        const dst = join(targetNm, ws.name);
        symlinkSync(ws.sourceDir, dst, linkKind);
        workspaceLinks += 1;
      }
    }
  }

  const stamp = {
    schema: DEPS_CACHE_SCHEMA,
    lock_hash: expectedLockHash,
    cache_dir: cacheRoot,
    node_version: process.versions.node,
    linked_at: new Date().toISOString(),
  };
  writeFileSync(join(root, RELEASE_DEPS_STAMP_FILENAME), `${JSON.stringify(stamp, null, 2)}\n`, "utf8");
  return { linkedDirs, copiedFiles, workspaceLinks };
}

/**
 * Bootstraps `<depsRoot>/<expectedLockHash>` in O(1) via NTFS rename from a stopped,
 * verified previous release (`app-prev`) whose lockfile hash matches identically, then
 * immediately re-links `app-prev/node_modules` and restores its materialized `@testlab/*`
 * packages so `app-prev` remains 100% runnable for rollback.
 *
 * Never mutates a running `app/` directory; fails safely without harming `app-prev` on
 * cross-volume depsRoot (EXDEV) or missing/incomplete packages.
 */
export function seedDepsCacheFromPreviousRelease(appPrevDir, depsRoot, expectedLockHash) {
  if (!LOCK_HASH_RE.test(expectedLockHash)) {
    return { seeded: false, reason: "invalid_lock_hash" };
  }
  const finalCacheDir = join(depsRoot, expectedLockHash);
  if (isValidDepsCacheEntry(finalCacheDir, expectedLockHash)) {
    return { seeded: false, reason: "cache_already_valid", cacheDir: finalCacheDir };
  }
  if (!pathExistsAny(appPrevDir) || lstatSync(appPrevDir).isSymbolicLink() || !lstatSync(appPrevDir).isDirectory()) {
    return { seeded: false, reason: "no_app_prev" };
  }
  if (!existsSync(join(appPrevDir, ".hub-build.json"))) {
    return { seeded: false, reason: "prev_missing_build_stamp" };
  }
  if (pathExistsAny(join(appPrevDir, RELEASE_DEPS_STAMP_FILENAME))) {
    return { seeded: false, reason: "prev_already_linked" };
  }

  let prevHash;
  try {
    prevHash = computeDepsLockHash(appPrevDir);
  } catch {
    return { seeded: false, reason: "prev_manifest_invalid" };
  }
  if (prevHash !== expectedLockHash) {
    return { seeded: false, reason: "lock_hash_mismatch", prevHash };
  }

  const prevRoot = realpathSync.native(appPrevDir);
  const prevNm = join(prevRoot, "node_modules");
  const prevTestlab = join(prevNm, "@testlab");
  const stashTestlab = join(prevRoot, ".hub-testlab-stash");
  if (pathExistsAny(stashTestlab)) {
    return { seeded: false, reason: "stale_stash_present" };
  }
  if (!pathExistsAny(prevNm) || lstatSync(prevNm).isSymbolicLink() || !lstatSync(prevNm).isDirectory()) {
    return { seeded: false, reason: "prev_nm_not_real_dir" };
  }
  if (!existsSync(join(prevNm, ".bin")) || !existsSync(join(prevNm, "typescript")) || !existsSync(join(prevNm, "vite"))) {
    return { seeded: false, reason: "prev_nm_incomplete" };
  }
  if (!pathExistsAny(prevTestlab) || lstatSync(prevTestlab).isSymbolicLink() || !lstatSync(prevTestlab).isDirectory()) {
    return { seeded: false, reason: "prev_testlab_missing" };
  }
  const prevTestlabChildren = readdirSync(prevTestlab);
  if (prevTestlabChildren.length === 0) {
    return { seeded: false, reason: "prev_testlab_empty" };
  }
  // Ensure @testlab entries inside app-prev are already materialized directories (not junctions).
  for (const child of prevTestlabChildren) {
    if (lstatSync(join(prevTestlab, child)).isSymbolicLink()) {
      return { seeded: false, reason: "prev_testlab_has_symlinks" };
    }
  }
  // Ensure ALL third-party entries inside app-prev/node_modules are real dirs/files, not symlinks/junctions.
  for (const entry of readdirSync(prevNm)) {
    if (SKIPPED_SHARED_ENTRIES.has(entry)) continue;
    if (lstatSync(join(prevNm, entry)).isSymbolicLink()) {
      return { seeded: false, reason: `prev_nm_contains_symlink:${entry}` };
    }
  }

  // Verify prevRoot and depsRoot are on the SAME filesystem/volume BEFORE mutating app-prev.
  mkdirSync(depsRoot, { recursive: true });
  const depsReal = realpathSync.native(depsRoot);
  if (statSync(prevRoot).dev !== statSync(depsReal).dev) {
    return { seeded: false, reason: "cross_device_deps_root" };
  }

  const tmpCacheDir = join(depsReal, `${expectedLockHash}.seed-${process.pid}`);
  safeRmSync(tmpCacheDir);
  mkdirSync(tmpCacheDir, { recursive: true });

  let stashed = false;
  let movedNm = false;
  let finalizedCacheDir = null;
  let createdFinalCache = false;
  try {
    renameWithRetry(prevTestlab, stashTestlab);
    stashed = true;
    renameWithRetry(prevNm, join(tmpCacheDir, "node_modules"));
    movedNm = true;
    const finalized = finalizeDepsCacheEntry(tmpCacheDir, depsReal, expectedLockHash);
    finalizedCacheDir = finalized.cacheDir;
    createdFinalCache = !finalized.alreadyPresent;
    linkReleaseNodeModules(prevRoot, finalizedCacheDir, expectedLockHash, {
      allowAnyBasename: true,
      omitTestlabDir: true,
    });
    renameWithRetry(stashTestlab, join(prevRoot, "node_modules", "@testlab"));
    stashed = false;
    return { seeded: true, cacheDir: finalizedCacheDir };
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    // Restore app-prev cleanly before deleting tmpCacheDir so node_modules is never lost.
    if (movedNm) {
      if (finalizedCacheDir && createdFinalCache) {
        // linkReleaseNodeModules may have created partial junctions at prevNm — remove junctions only,
        // then move the real node_modules directory back out of finalizedCacheDir to prevNm.
        safeRmSync(prevNm);
        safeRmSync(join(prevRoot, RELEASE_DEPS_STAMP_FILENAME));
        const srcNm = join(finalizedCacheDir, "node_modules");
        if (pathExistsAny(srcNm) && !pathExistsAny(prevNm)) {
          try {
            renameWithRetry(srcNm, prevNm);
            safeRmSync(finalizedCacheDir);
            movedNm = false;
          } catch {
            // Best-effort restore.
          }
        }
      } else {
        const movedBackSrc = join(tmpCacheDir, "node_modules");
        if (pathExistsAny(movedBackSrc) && !pathExistsAny(prevNm)) {
          try {
            renameWithRetry(movedBackSrc, prevNm);
            movedNm = false;
          } catch {
            // Best-effort restore.
          }
        }
      }
    }
    if (stashed && pathExistsAny(stashTestlab) && pathExistsAny(prevNm)) {
      try {
        safeRmSync(prevTestlab);
        renameWithRetry(stashTestlab, prevTestlab);
        stashed = false;
      } catch {
        // Best-effort restore.
      }
    }
    safeRmSync(tmpCacheDir);
    return { seeded: false, reason: `seed_failed:${message}` };
  }
}

function detectPinnedHashFromJunctions(releaseDir, depsRoot) {
  const probe = join(releaseDir, "node_modules", ".bin");
  try {
    if (!lstatSync(probe).isSymbolicLink()) return null;
    const realBin = realpathSync.native(probe);
    const realDeps = realpathSync.native(depsRoot);
    const prefix = `${canonicalizeForCompare(realDeps)}${sep}`;
    const targetNorm = canonicalizeForCompare(realBin);
    if (!targetNorm.startsWith(prefix)) return null;
    const rel = realBin.slice(realDeps.length + 1);
    const firstSeg = rel.split(/[\\/]/)[0] ?? "";
    return LOCK_HASH_RE.test(firstSeg) ? firstSeg : null;
  } catch {
    return null;
  }
}

/**
 * Prunes unreferenced `deps/<16-hex>` entries (always preserving every lock_hash pinned by
 * `app` or `app-prev` via `.hub-deps-hash` OR live junction targets, plus `extraKeepHashes`
 * and up to `maxRetainedEntries` total entries), removes stale `<16-hex>.(tmp|seed-)*` dirs,
 * ignores any unrelated directories in `depsRoot`, and prunes old `staging/app-failed-*` trees.
 */
export function pruneDepsCacheAndStaging(options) {
  const {
    dataRoot,
    depsRoot,
    extraKeepHashes = [],
    maxRetainedEntries = 2,
    maxFailedDirs = 1,
  } = options;

  const pinned = new Set(extraKeepHashes.filter((h) => typeof h === "string" && LOCK_HASH_RE.test(h)));
  for (const rel of ["app", "app-prev"]) {
    const relDir = join(dataRoot, rel);
    const stamp = readJsonSafe(join(relDir, RELEASE_DEPS_STAMP_FILENAME));
    if (stamp && typeof stamp.lock_hash === "string" && LOCK_HASH_RE.test(stamp.lock_hash)) {
      pinned.add(stamp.lock_hash);
    }
    const junctionHash = detectPinnedHashFromJunctions(relDir, depsRoot);
    if (junctionHash) {
      pinned.add(junctionHash);
    }
  }

  const removedDeps = [];
  const removedTmp = [];
  const keptDeps = [];

  if (existsSync(depsRoot)) {
    const readyEntries = [];
    for (const entry of readdirSync(depsRoot, { withFileTypes: true })) {
      if (!entry.isDirectory()) continue;
      const fullPath = join(depsRoot, entry.name);
      if (STALE_TMP_OR_SEED_RE.test(entry.name)) {
        safeRmSync(fullPath);
        removedTmp.push(entry.name);
        continue;
      }
      if (!LOCK_HASH_RE.test(entry.name)) {
        // Never touch unrelated directories inside depsRoot.
        continue;
      }
      const stamp = readJsonSafe(join(fullPath, DEPS_READY_FILENAME));
      const mtimeMs = stamp?.created_at ? Date.parse(stamp.created_at) || lstatSync(fullPath).mtimeMs : lstatSync(fullPath).mtimeMs;
      readyEntries.push({ name: entry.name, fullPath, mtimeMs, valid: isValidDepsCacheEntry(fullPath, entry.name) });
    }

    readyEntries.sort((a, b) => b.mtimeMs - a.mtimeMs);
    const existingPinnedCount = readyEntries.filter((item) => pinned.has(item.name)).length;
    let remainingNonPinnedSlots = Math.max(0, maxRetainedEntries - existingPinnedCount);
    for (const item of readyEntries) {
      if (pinned.has(item.name)) {
        keptDeps.push(item.name);
        continue;
      }
      if (item.valid && remainingNonPinnedSlots > 0) {
        keptDeps.push(item.name);
        remainingNonPinnedSlots -= 1;
        continue;
      }
      safeRmSync(item.fullPath);
      removedDeps.push(item.name);
    }
  }

  const removedFailed = [];
  const stagingDir = join(dataRoot, "staging");
  if (existsSync(stagingDir)) {
    const failedDirs = [];
    for (const entry of readdirSync(stagingDir, { withFileTypes: true })) {
      if (!entry.isDirectory() || !entry.name.startsWith("app-failed-")) continue;
      const fullPath = join(stagingDir, entry.name);
      failedDirs.push({ name: entry.name, fullPath, mtimeMs: lstatSync(fullPath).mtimeMs });
    }
    failedDirs.sort((a, b) => b.mtimeMs - a.mtimeMs);
    for (const stale of failedDirs.slice(Math.max(0, maxFailedDirs))) {
      safeRmSync(stale.fullPath);
      removedFailed.push(stale.name);
    }
  }

  return {
    pinned: [...pinned],
    keptDeps,
    removedDeps,
    removedTmp,
    removedFailed,
  };
}

function runCli(argv) {
  const [cmd, ...args] = argv;
  if (cmd === "hash") {
    const [appDir] = args;
    const lockHash = computeDepsLockHash(appDir);
    process.stdout.write(`${JSON.stringify({ lock_hash: lockHash, node_major: currentNodeMajor() })}\n`);
    return;
  }
  if (cmd === "check") {
    const [depsRoot, lockHash] = args;
    const cacheDir = join(depsRoot, lockHash);
    const valid = isValidDepsCacheEntry(cacheDir, lockHash);
    process.stdout.write(`${JSON.stringify({ valid, cache_dir: cacheDir })}\n`);
    return;
  }
  if (cmd === "seed-from-prev") {
    const [appPrevDir, depsRoot, lockHash] = args;
    const res = seedDepsCacheFromPreviousRelease(appPrevDir, depsRoot, lockHash);
    process.stdout.write(`${JSON.stringify(res)}\n`);
    return;
  }
  if (cmd === "stage-manifests") {
    const [stageDir, tmpCacheDir] = args;
    const res = stageDepsManifests(stageDir, tmpCacheDir);
    process.stdout.write(`${JSON.stringify(res)}\n`);
    return;
  }
  if (cmd === "finalize") {
    const [tmpCacheDir, depsRoot, lockHash] = args;
    const res = finalizeDepsCacheEntry(tmpCacheDir, depsRoot, lockHash);
    process.stdout.write(`${JSON.stringify(res)}\n`);
    return;
  }
  if (cmd === "link") {
    const [stageDir, cacheEntryDir, lockHash, flag] = args;
    const res = linkReleaseNodeModules(stageDir, cacheEntryDir, lockHash, {
      allowAnyBasename: flag === "--allow-any-basename",
    });
    process.stdout.write(`${JSON.stringify(res)}\n`);
    return;
  }
  if (cmd === "prune") {
    const [dataRoot, depsRoot, ...keepHashes] = args;
    const res = pruneDepsCacheAndStaging({ dataRoot, depsRoot, extraKeepHashes: keepHashes });
    process.stdout.write(`${JSON.stringify(res)}\n`);
    return;
  }
  throw new Error(`Unknown hub-deps-cache command: ${cmd ?? "<none>"}`);
}

if (process.argv[1] && canonicalizeForCompare(process.argv[1]) === canonicalizeForCompare(fileURLToPath(import.meta.url))) {
  try {
    runCli(process.argv.slice(2));
  } catch (err) {
    process.stderr.write(`${err instanceof Error ? err.message : String(err)}\n`);
    process.exitCode = 1;
  }
}
