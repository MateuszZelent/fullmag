import { spawnSync } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { join, posix, relative, resolve, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  filterCanonicalComputePreviewMatchLines,
  LEGACY_PATH_PATTERN,
  shouldFailSearchCheck,
} from "./api-hygiene-rules.mjs";

const appRoot = fileURLToPath(new URL("..", import.meta.url));
const productionSourceGlobs = [
  "--glob",
  "!**/*.test.*",
  "--glob",
  "!**/*.spec.*",
];

const checks = [
  {
    args: [
      "\\bfetch\\s*\\(",
      "src",
      "--glob",
      "!src/kernel/api/**",
      "--glob",
      "!src/kernel/api/generated/**",
      ...productionSourceGlobs,
    ],
    label: "direct fetch outside kernel API",
  },
  {
    args: [
      "apps/web|ControlRoomContext|normalizeSession|mergeSession",
      "src",
      "--glob",
      "!**/*.test.*",
      "--glob",
      "!**/*.spec.*",
    ],
    label: "legacy frontend imports or state models",
  },
  {
    args: [
      "\"/v2/",
      "src",
      "--glob",
      "!src/kernel/api/**",
      "--glob",
      "!src/kernel/api/generated/**",
      ...productionSourceGlobs,
    ],
    label: "hand-built v2 endpoint strings outside API/generated",
  },
  {
    args: [
      "-i",
      "--line-number",
      "--no-heading",
      LEGACY_PATH_PATTERN,
      "src",
      "--glob",
      "!src/kernel/api/generated/**",
      ...productionSourceGlobs,
    ],
    label: "legacy live/bootstrap/poll/preview path",
    filterMatches: filterCanonicalComputePreviewMatchLines,
  },
];

function globToRegex(glob) {
  let out = "^";
  for (let i = 0; i < glob.length; i += 1) {
    const ch = glob[i];
    if (ch === "*" && glob[i + 1] === "*") {
      if (glob[i + 2] === "/") {
        out += "(?:.*/)?";
        i += 2;
      } else {
        out += ".*";
        i += 1;
      }
    } else if (ch === "*") {
      out += "[^/]*";
    } else if (ch === "?") {
      out += "[^/]";
    } else {
      out += ch.replace(/[.+^${}()|[\]\\]/gu, "\\$&");
    }
  }
  out += "$";
  return new RegExp(out, "u");
}

function collectFilesRecursive(dirPath, files = []) {
  for (const entry of readdirSync(dirPath, { withFileTypes: true })) {
    if (entry.name === ".git" || entry.name === "node_modules") continue;
    const fullPath = join(dirPath, entry.name);
    if (entry.isDirectory()) {
      collectFilesRecursive(fullPath, files);
    } else if (entry.isFile()) {
      files.push(fullPath);
    }
  }
  return files;
}

export function runNodeRegexFallback(root, args) {
  let caseInsensitive = false;
  let lineNumbers = false;
  const excludeRegexes = [];
  const positional = [];

  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    if (arg === "-i") {
      caseInsensitive = true;
    } else if (arg === "--line-number") {
      lineNumbers = true;
    } else if (arg === "--no-heading") {
      // Output format already omits per-file headings.
    } else if (arg === "--glob") {
      const pattern = args[i + 1] ?? "";
      i += 1;
      if (pattern.startsWith("!")) {
        excludeRegexes.push(globToRegex(pattern.slice(1)));
      }
    } else {
      positional.push(arg);
    }
  }

  const [pattern, targetDir = "src"] = positional;
  if (!pattern) {
    return { status: 2, stdout: "", stderr: "missing search pattern" };
  }

  const regex = new RegExp(pattern, caseInsensitive ? "iu" : "u");
  const searchRoot = resolve(root, targetDir);
  let files;
  try {
    files = collectFilesRecursive(searchRoot).sort();
  } catch (error) {
    return {
      status: 2,
      stdout: "",
      stderr: error instanceof Error ? error.message : String(error),
    };
  }

  const matchedLines = [];
  for (const filePath of files) {
    const relPath = relative(root, filePath).split(sep).join(posix.sep);
    if (excludeRegexes.some((re) => re.test(relPath))) {
      continue;
    }
    const content = readFileSync(filePath, "utf8");
    const lines = content.split(/\r?\n/u);
    for (let idx = 0; idx < lines.length; idx += 1) {
      if (regex.test(lines[idx])) {
        matchedLines.push(
          lineNumbers ? `${relPath}:${idx + 1}:${lines[idx]}` : `${relPath}:${lines[idx]}`,
        );
      }
    }
  }

  return {
    status: matchedLines.length > 0 ? 0 : 1,
    stdout: matchedLines.join("\n"),
    stderr: "",
  };
}

export function findApiHygieneFailures(root = appRoot, { forceNodeFallback = false } = {}) {
  const failures = [];
  for (const check of checks) {
    let result = forceNodeFallback
      ? runNodeRegexFallback(root, check.args)
      : spawnSync("rg", check.args, { cwd: root, encoding: "utf8" });
    if (!forceNodeFallback && result.error?.code === "ENOENT") {
      result = runNodeRegexFallback(root, check.args);
    }
    if (!shouldFailSearchCheck(result.status, result.stdout, check.filterMatches)) {
      continue;
    }
    failures.push({
      kind: result.status === 0 ? "failure" : "error",
      label: check.label,
      output: result.status === 0
        ? (check.filterMatches ? check.filterMatches(result.stdout) : result.stdout)
        : result.error?.message || result.stderr || result.stdout || "",
    });
  }
  return failures;
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  const regressionTests = spawnSync(
    process.execPath,
    ["--test", fileURLToPath(new URL("./check-api-hygiene-rules.node-test.mjs", import.meta.url))],
    { cwd: appRoot, encoding: "utf8" },
  );
  let failed = regressionTests.status !== 0;
  if (failed) {
    console.error("API hygiene rule regressions failed");
    console.error(regressionTests.error?.message || [regressionTests.stderr, regressionTests.stdout].filter(Boolean).join("\n"));
  }
  const failures = findApiHygieneFailures();
  for (const failure of failures) {
    console.error(`API hygiene check ${failure.kind === "failure" ? "failed" : "errored"}: ${failure.label}`);
    console.error(failure.output);
  }
  if (failed || failures.length > 0) process.exit(1);
}
