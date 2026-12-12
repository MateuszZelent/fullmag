import { copyFileSync, cpSync, lstatSync, mkdirSync, readFileSync, realpathSync, unlinkSync } from "node:fs";
import { basename, isAbsolute, join, relative, resolve } from "node:path";
import { pathToFileURL } from "node:url";

function manifest(dir) {
  return JSON.parse(readFileSync(join(dir, "package.json"), "utf8"));
}

// npm on Windows creates absolute junctions into app-next. Once the updater renames
// it to app, those links can either break or load code from the *next* update.
export async function prepareHub(stage) {
  // Windows can expose a short (8.3) or aliased parent for TEMP. Canonicalize it
  // before comparing children, while rejecting redirects of the staging tree itself.
  if (basename(stage).toLowerCase() !== "app-next" || !lstatSync(stage).isDirectory()) {
    throw new Error("Expected an app-next directory, not a link");
  }
  const root = realpathSync.native(stage);
  const scope = join(root, "node_modules", "@testlab");
  if (relative(scope, realpathSync.native(scope))) {
    throw new Error("Expected an isolated app-next/node_modules/@testlab directory");
  }

  // Check every link before detaching any of them. Never recurse through an npm link.
  const packages = manifest(root).workspaces.map((workspace) => {
    const source = resolve(root, workspace);
    const local = relative(root, source);
    if (!local || local.startsWith("..") || isAbsolute(local) || relative(source, realpathSync.native(source))) {
      throw new Error("Invalid Hub workspace: " + workspace);
    }
    const { name } = manifest(source);
    if (!/^@testlab\/[a-z0-9-]+$/.test(name)) throw new Error("Invalid Hub package: " + name);
    const link = join(root, "node_modules", name);
    if (!lstatSync(link).isSymbolicLink() || relative(source, realpathSync.native(link))) {
      throw new Error("Expected an npm workspace junction for " + name);
    }
    return { name, source, link };
  });

  for (const { name, source, link } of packages) {
    unlinkSync(link);
    mkdirSync(link);
    copyFileSync(join(source, "package.json"), join(link, "package.json"));
    cpSync(join(source, "dist"), join(link, "dist"), { recursive: true });
    if (name === "@testlab/contracts") {
      copyFileSync(join(source, "scenario-v1.schema.json"), join(link, "scenario-v1.schema.json"));
    }
  }

  // Exercise the server's ESM imports without running main.js or opening the live DB.
  await import(pathToFileURL(join(root, "portal/api/dist/index.js")).href);
}

// Already installed updaters only refresh their PowerShell script after a healthy
// start. Their existing npm run build must produce the portable release by itself.
const root = resolve(import.meta.dirname, "../..");
if (process.platform === "win32" && basename(root).toLowerCase() === "app-next") {
  await prepareHub(root);
}
