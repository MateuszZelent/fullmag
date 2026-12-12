import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, symlinkSync, unlinkSync, writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";

import { prepareHub } from "./prepare-hub.mjs";

function put(file, content) {
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(file, typeof content === "string" ? content : JSON.stringify(content));
}

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "FullMagValid update "));
  t.after(() => rmSync(root, { recursive: true, force: true, maxRetries: 3 }));
  return { root, next: join(root, "app-next"), app: join(root, "app"), prev: join(root, "app-prev") };
}

function stage(next, release) {
  const workspaces = ["contracts", "portal/orchestration", "portal/api"];
  put(join(next, "package.json"), { type: "module", workspaces });
  mkdirSync(join(next, "node_modules/@testlab"), { recursive: true });
  for (const workspace of workspaces) {
    const name = "@testlab/" + workspace.split("/").at(-1);
    put(join(next, workspace, "package.json"), {
      type: "module", name, exports: { ".": "./dist/index.js", "./schema": "./scenario-v1.schema.json" },
    });
    symlinkSync(join(next, workspace), join(next, "node_modules", name), "junction");
  }
  put(join(next, "contracts/scenario-v1.schema.json"), { release });
  put(join(next, "contracts/dist/index.js"), "export const version = " + JSON.stringify(release));
  put(join(next, "portal/orchestration/dist/index.js"), "export { version } from '@testlab/contracts'");
  put(join(next, "portal/api/dist/index.js"), "export { version } from '@testlab/orchestration'");
  put(join(next, "portal/api/dist/main.js"), "throw new Error('must not launch the server in preflight')");
}

function checkRelease(app, expected) {
  const version = execFileSync(process.execPath, ["--input-type=module", "-e", [
    "import { version } from './portal/api/dist/index.js'",
    "import schema from '@testlab/contracts/schema' with { type: 'json' }",
    "console.log(version, schema.release)",
  ].join(";")], { cwd: app, encoding: "utf8" });
  assert.equal(version.trim(), expected + " " + expected);
}

test("two Windows swaps keep the running Hub independent of staging and support rollback", async (t) => {
  const { root, next, app, prev } = fixture(t);
  stage(next, "first");
  await prepareHub(next);
  renameSync(next, app);
  checkRelease(app, "first");

  stage(next, "second");
  checkRelease(app, "first");
  await prepareHub(next);
  renameSync(app, prev);
  renameSync(next, app);
  checkRelease(app, "second");
  checkRelease(prev, "first");

  renameSync(app, join(root, "failed"));
  renameSync(prev, app);
  checkRelease(app, "first");
});

test("the parent can be an NTFS alias but app-next itself must not be a junction", async (t) => {
  const { root, next } = fixture(t);
  const parent = join(root, "long directory name");
  const alias = join(root, "alias");
  const stagePath = join(parent, "app-next");
  stage(stagePath, "release");
  symlinkSync(stagePath, next, "junction");
  await assert.rejects(prepareHub(next), /app-next/);
  symlinkSync(parent, alias, "junction");
  await prepareHub(join(alias, "app-next"));
  checkRelease(stagePath, "release");
});

test("a missing runtime dependency fails before stopping the running server", async (t) => {
  const { next } = fixture(t);
  stage(next, "bad");
  put(join(next, "portal/orchestration/dist/index.js"), "import '@testlab/missing'");
  await assert.rejects(prepareHub(next), /@testlab\/missing/);
});

test("unexpected junctions or ordinary directories are never removed", async (t) => {
  const { next, app } = fixture(t);
  stage(next, "next");
  const link = join(next, "node_modules/@testlab/orchestration");
  unlinkSync(link);
  put(join(app, "keep"), "live");
  symlinkSync(app, link, "junction");
  await assert.rejects(prepareHub(next), /@testlab\/orchestration/);
  assert.ok(lstatSync(link).isSymbolicLink());
  assert.equal(readFileSync(join(app, "keep"), "utf8"), "live");
  unlinkSync(link);
  put(join(link, "keep"), "local");
  await assert.rejects(prepareHub(next), /@testlab\/orchestration/);
  assert.ok(existsSync(join(link, "keep")));
  assert.ok(lstatSync(join(next, "node_modules/@testlab/contracts")).isSymbolicLink());
});
