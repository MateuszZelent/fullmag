import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  renameSync,
  rmSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";

import {
  computeDepsLockHash,
  DEPS_READY_FILENAME,
  finalizeDepsCacheEntry,
  isValidDepsCacheEntry,
  linkReleaseNodeModules,
  pruneDepsCacheAndStaging,
  RELEASE_DEPS_STAMP_FILENAME,
  seedDepsCacheFromPreviousRelease,
  stageDepsManifests,
} from "./hub-deps-cache.mjs";
import { prepareHub } from "./prepare-hub.mjs";

function put(file, content) {
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(file, typeof content === "string" ? content : JSON.stringify(content, null, 2));
}

function makeFixture(t) {
  const root = mkdtempSync(join(tmpdir(), "FullMagValid-deps-"));
  t.after(() => rmSync(root, { recursive: true, force: true, maxRetries: 3 }));
  return {
    root,
    deps: join(root, "deps"),
    next: join(root, "app-next"),
    app: join(root, "app"),
    prev: join(root, "app-prev"),
  };
}

function writeReleaseTree(dir, release, lockVersion = "1.0.0") {
  const workspaces = ["contracts", "portal/orchestration", "portal/api"];
  put(join(dir, "package.json"), { type: "module", workspaces });
  put(join(dir, "package-lock.json"), { name: "testlab", lockfileVersion: 3, version: lockVersion });
  for (const ws of workspaces) {
    const name = "@testlab/" + ws.split("/").at(-1);
    put(join(dir, ws, "package.json"), {
      type: "module",
      name,
      version: "0.1.0",
      exports: { ".": "./dist/index.js", "./schema": "./scenario-v1.schema.json" },
    });
  }
  put(join(dir, "contracts/scenario-v1.schema.json"), { release });
  put(join(dir, "contracts/dist/index.js"), `export const version = ${JSON.stringify(release)};`);
  put(
    join(dir, "portal/orchestration/dist/index.js"),
    "import { tag } from 'third-party-lib'; export { version } from '@testlab/contracts'; export const depTag = tag;",
  );
  put(
    join(dir, "portal/api/dist/index.js"),
    "export { version, depTag } from '@testlab/orchestration';",
  );
  put(join(dir, "portal/api/dist/main.js"), "throw new Error('must not execute main.js');");
}

function populateFakeThirdPartyNodeModules(nmDir, tagValue) {
  put(join(nmDir, ".bin/tsc"), "#!/bin/sh\necho tsc\n");
  put(join(nmDir, ".package-lock.json"), { lockfileVersion: 3 });
  put(join(nmDir, "typescript/package.json"), { name: "typescript" });
  put(join(nmDir, "vite/package.json"), { name: "vite" });
  put(join(nmDir, "third-party-lib/package.json"), {
    name: "third-party-lib",
    type: "module",
    exports: "./index.js",
  });
  put(join(nmDir, "third-party-lib/index.js"), `export const tag = ${JSON.stringify(tagValue)};`);
  put(join(nmDir, ".vite-temp/stale.txt"), "should be stripped");
}

function verifyReleaseImport(appDir, expectedRelease, expectedTag) {
  const out = execFileSync(
    process.execPath,
    [
      "--input-type=module",
      "-e",
      [
        "import { version, depTag } from './portal/api/dist/index.js';",
        "import schema from '@testlab/contracts/schema' with { type: 'json' };",
        "console.log(version, schema.release, depTag);",
      ].join(""),
    ],
    { cwd: appDir, encoding: "utf8" },
  );
  assert.equal(out.trim(), `${expectedRelease} ${expectedRelease} ${expectedTag}`);
}

test("computeDepsLockHash is stable across code edits and changes on lockfile or workspace manifest edits", (t) => {
  const { next } = makeFixture(t);
  writeReleaseTree(next, "v1", "1.0.0");
  const h1 = computeDepsLockHash(next);
  assert.match(h1, /^[a-f0-9]{16}$/);

  // Code-only edit keeps lock hash identical.
  put(join(next, "contracts/dist/index.js"), 'export const version = "v2";');
  assert.equal(computeDepsLockHash(next), h1);

  // package-lock.json change invalidates hash.
  put(join(next, "package-lock.json"), { name: "testlab", lockfileVersion: 3, version: "1.0.1" });
  const h2 = computeDepsLockHash(next);
  assert.notEqual(h2, h1);

  // Workspace package.json change also invalidates hash.
  put(join(next, "portal/api/package.json"), {
    type: "module",
    name: "@testlab/api",
    version: "0.2.0",
  });
  const h3 = computeDepsLockHash(next);
  assert.notEqual(h3, h2);
});

test("linked deps cache integrates end-to-end with prepareHub, two swaps, lockfile upgrade, and rollback", async (t) => {
  const { root, deps, next, app, prev } = makeFixture(t);

  // Release 1 with lockfile v1 -> cold cache populate + link + prepareHub
  writeReleaseTree(next, "rel1", "1.0.0");
  const h1 = computeDepsLockHash(next);
  const tmp1 = join(deps, `${h1}.tmp`);
  stageDepsManifests(next, tmp1);
  assert.equal(existsSync(join(tmp1, "contracts/dist/index.js")), false);
  populateFakeThirdPartyNodeModules(join(tmp1, "node_modules"), "dep-v1");
  put(join(tmp1, "node_modules/@testlab/contracts/index.js"), "must be stripped");
  const { cacheDir: cache1 } = finalizeDepsCacheEntry(tmp1, deps, h1);
  assert.equal(isValidDepsCacheEntry(cache1, h1), true);
  assert.equal(existsSync(join(cache1, "node_modules/@testlab")), false);
  assert.equal(existsSync(join(cache1, "node_modules/.vite-temp")), false);

  const link1 = linkReleaseNodeModules(next, cache1, h1);
  assert.ok(link1.linkedDirs >= 4);
  assert.equal(link1.workspaceLinks, 3);
  await prepareHub(next);
  renameSync(next, app);
  verifyReleaseImport(app, "rel1", "dep-v1");

  // Release 2 with IDENTICAL lockfile v1 -> cache HIT, zero npm ci, independent @testlab!
  writeReleaseTree(next, "rel2", "1.0.0");
  assert.equal(computeDepsLockHash(next), h1);
  linkReleaseNodeModules(next, cache1, h1);
  await prepareHub(next);
  renameSync(app, prev);
  renameSync(next, app);
  verifyReleaseImport(app, "rel2", "dep-v1");
  verifyReleaseImport(prev, "rel1", "dep-v1");

  // Removing app-prev via rmSync must NOT damage shared deps cache or running app!
  rmSync(prev, { recursive: true, force: true });
  assert.equal(isValidDepsCacheEntry(cache1, h1), true);
  verifyReleaseImport(app, "rel2", "dep-v1");

  // Release 3 with NEW lockfile v2 -> new cache entry h2, rollback to app-prev (h1) stays intact!
  writeReleaseTree(next, "rel3", "2.0.0");
  const h2 = computeDepsLockHash(next);
  assert.notEqual(h2, h1);
  const tmp2 = join(deps, `${h2}.tmp`);
  stageDepsManifests(next, tmp2);
  populateFakeThirdPartyNodeModules(join(tmp2, "node_modules"), "dep-v2");
  const { cacheDir: cache2 } = finalizeDepsCacheEntry(tmp2, deps, h2);
  linkReleaseNodeModules(next, cache2, h2);
  await prepareHub(next);
  renameSync(app, prev);
  renameSync(next, app);
  verifyReleaseImport(app, "rel3", "dep-v2");
  verifyReleaseImport(prev, "rel2", "dep-v1");

  // Simulate rollback to prev (which uses older lock hash h1).
  mkdirSync(join(root, "staging"), { recursive: true });
  renameSync(app, join(root, "staging/app-failed-rel3"));
  renameSync(prev, app);
  verifyReleaseImport(app, "rel2", "dep-v1");
});

test("seedDepsCacheFromPreviousRelease bootstraps cache in O(1) while keeping app-prev runnable for rollback", (t) => {
  const { deps, prev } = makeFixture(t);
  writeReleaseTree(prev, "legacy-prev", "1.0.0");
  put(join(prev, ".hub-build.json"), { commit_sha: "a".repeat(40) });
  populateFakeThirdPartyNodeModules(join(prev, "node_modules"), "dep-legacy");
  // Simulate already materialized @testlab packages inside legacy app-prev/node_modules/@testlab.
  for (const [ws, name] of [
    ["contracts", "@testlab/contracts"],
    ["portal/orchestration", "@testlab/orchestration"],
    ["portal/api", "@testlab/api"],
  ]) {
    const dst = join(prev, "node_modules", name);
    mkdirSync(join(dst, "dist"), { recursive: true });
    writeFileSync(join(dst, "package.json"), readFileSync(join(prev, ws, "package.json")));
    writeFileSync(join(dst, "dist/index.js"), readFileSync(join(prev, ws, "dist/index.js")));
    if (name === "@testlab/contracts") {
      writeFileSync(
        join(dst, "scenario-v1.schema.json"),
        readFileSync(join(prev, ws, "scenario-v1.schema.json")),
      );
    }
  }

  const expectedHash = computeDepsLockHash(prev);
  const res = seedDepsCacheFromPreviousRelease(prev, deps, expectedHash);
  assert.equal(res.seeded, true);
  assert.equal(isValidDepsCacheEntry(join(deps, expectedHash), expectedHash), true);
  assert.equal(existsSync(join(prev, RELEASE_DEPS_STAMP_FILENAME)), true);
  // Materialized @testlab inside app-prev must remain non-symlink directories and app-prev must still run.
  assert.equal(lstatSync(join(prev, "node_modules/@testlab/contracts")).isSymbolicLink(), false);
  verifyReleaseImport(prev, "legacy-prev", "dep-legacy");
});

test("pruneDepsCacheAndStaging preserves pinned app + app-prev hashes and removes stale deps, tmp, and old app-failed-*", (t) => {
  const { root, deps, app, prev } = makeFixture(t);
  const hashes = ["1111111111111111", "2222222222222222", "3333333333333333", "4444444444444444"];
  for (let i = 0; i < hashes.length; i += 1) {
    const h = hashes[i];
    const tmp = join(deps, `${h}.tmp`);
    populateFakeThirdPartyNodeModules(join(tmp, "node_modules"), `v${i}`);
    const { cacheDir } = finalizeDepsCacheEntry(tmp, deps, h);
    // Space out timestamps deterministically
    const stampPath = join(cacheDir, DEPS_READY_FILENAME);
    const stamp = JSON.parse(readFileSync(stampPath, "utf8"));
    stamp.created_at = new Date(Date.UTC(2026, 0, 1 + i)).toISOString();
    writeFileSync(stampPath, JSON.stringify(stamp));
  }
  // Create an unrelated directory inside depsRoot — prune MUST NEVER touch it.
  const unrelatedDir = join(deps, "user-important-folder");
  mkdirSync(unrelatedDir, { recursive: true });
  writeFileSync(join(unrelatedDir, "keep.txt"), "do-not-delete");
  mkdirSync(join(deps, "deadbeefdeadbeef.tmp-99"), { recursive: true });
  mkdirSync(join(deps, "not-a-hash.tmp"), { recursive: true });

  // Pin oldest hash (0) in app-prev ONLY via live junction (no .hub-deps-hash stamp!) and newest (3) via stamp.
  writeReleaseTree(prev, "prev-linked", "1.0.0");
  linkReleaseNodeModules(prev, join(deps, hashes[0]), hashes[0], { allowAnyBasename: true });
  rmSync(join(prev, RELEASE_DEPS_STAMP_FILENAME), { force: true });
  put(join(app, RELEASE_DEPS_STAMP_FILENAME), { lock_hash: hashes[3] });

  // Create 3 old app-failed-* staging trees -> keep only the 1 newest.
  const failedNames = ["app-failed-old1", "app-failed-old2", "app-failed-newest"];
  for (let i = 0; i < failedNames.length; i += 1) {
    const dir = join(root, "staging", failedNames[i]);
    mkdirSync(dir, { recursive: true });
    const ts = new Date(Date.UTC(2026, 0, 10 + i));
    utimesSync(dir, ts, ts);
  }

  const summary = pruneDepsCacheAndStaging({
    dataRoot: root,
    depsRoot: deps,
    maxRetainedEntries: 2,
    maxFailedDirs: 1,
  });

  assert.deepEqual(summary.keptDeps.sort(), [hashes[0], hashes[3]].sort());
  assert.deepEqual(summary.removedDeps.sort(), [hashes[1], hashes[2]].sort());
  assert.deepEqual(summary.removedTmp, ["deadbeefdeadbeef.tmp-99"]);
  assert.deepEqual(summary.removedFailed.sort(), ["app-failed-old1", "app-failed-old2"]);
  assert.equal(existsSync(join(deps, hashes[0])), true);
  assert.equal(existsSync(join(deps, hashes[3])), true);
  assert.equal(existsSync(join(deps, hashes[1])), false);
  assert.equal(existsSync(join(unrelatedDir, "keep.txt")), true);
  assert.equal(existsSync(join(deps, "not-a-hash.tmp")), true);
  assert.equal(existsSync(join(root, "staging/app-failed-newest")), true);
  assert.equal(existsSync(join(root, "staging/app-failed-old1")), false);
});

test("finalizeDepsCacheEntry fails closed when a workspace has nested non-hoisted node_modules", (t) => {
  const { deps, next } = makeFixture(t);
  writeReleaseTree(next, "nested", "1.0.0");
  const lockHash = computeDepsLockHash(next);
  const tmp = join(deps, `${lockHash}.tmp`);
  stageDepsManifests(next, tmp);
  populateFakeThirdPartyNodeModules(join(tmp, "node_modules"), "v1");
  mkdirSync(join(tmp, "contracts/node_modules/nested-pkg"), { recursive: true });
  writeFileSync(join(tmp, "contracts/node_modules/nested-pkg/package.json"), JSON.stringify({ name: "nested-pkg" }));

  assert.throws(
    () => finalizeDepsCacheEntry(tmp, deps, lockHash),
    /non-hoisted nested node_modules/,
  );
});
