/**
 * Read-only Fullmag built-package inventory scanner and safe post-build cleanup
 * for FullMagValid host provisioner (`Wariant A`, max 3 built versions on disk).
 *
 * Governance & Safety Contract (`AGENTS.md`):
 * - NEVER creates unlabeled Docker volumes: always verifies `fullmag-shared-packages-v1-*`
 *   existence and exact `com.fullmag.shared-build-storage.*` labels via `docker volume inspect`
 *   before any `docker run --mount`.
 * - NEVER touches `fullmag-shared-cargo-v1-*`, `fullmag-shared-pnpm-v1-*`, `storage/user-data`,
 *   `storage/results`, main checkout `fullmag-master-*` containers, or foreign worktrees.
 * - NEVER uses `docker system prune`, `docker image rm --force`, or `docker volume rm --force`.
 * - Uses official `backend_shared_store.Store.collect` (under `.gc.lock`, preserving active
 *   hardlinks) + `scripts/worktree_lifecycle.py trim-cache --apply` + fail-closed unused
 *   `fullmag/fullmag-worktree-valid-slot-*` image tag removal (`--no-trunc` full IDs).
 */

import { execFile } from "node:child_process";
import { existsSync } from "node:fs";
import path from "node:path";
import { defaultDiskProbe } from "./slot-pool.mjs";

/**
 * Non-streaming command runner backed by `execFile` (avoids touching `child_process.spawn`
 * so build-inventory probes remain isolated from streaming solver subprocess instrumentation).
 */
export function defaultBuildExecCommand(bin, args = [], opts = {}) {
  const timeoutMs = Number.isFinite(Number(opts.timeoutMs)) ? Number(opts.timeoutMs) : 60_000;
  return new Promise((resolve) => {
    execFile(
      bin,
      args,
      {
        cwd: opts.cwd,
        env: opts.env ? { ...process.env, ...opts.env } : process.env,
        encoding: "utf8",
        timeout: timeoutMs,
        maxBuffer: 16 * 1024 * 1024,
      },
      (error, stdout, stderr) => {
        if (!error) {
          resolve({ exitCode: 0, stdout: String(stdout ?? ""), stderr: String(stderr ?? "") });
          return;
        }
        const numericCode =
          typeof error.code === "number"
            ? error.code
            : error.killed
              ? 124
              : 1;
        resolve({
          exitCode: numericCode,
          stdout: String(stdout ?? ""),
          stderr: String(stderr ?? error.message ?? ""),
        });
      },
    );
  });
}

function isSafeDockerVolumeMountpoint(mountpoint) {
  if (typeof mountpoint !== "string" || !mountpoint.startsWith("/") || mountpoint.includes("\\")) {
    return false;
  }
  if (mountpoint === "/") return false;
  const parts = mountpoint.slice(1).split("/");
  if (parts.some((p) => p === "" || p === "." || p === "..")) {
    return false;
  }
  const lowered = mountpoint.toLowerCase();
  if (
    lowered.includes("/run/desktop/mnt/host") ||
    /\/mnt\/[a-z](?:\/|$)/.test(lowered) ||
    lowered.includes("/host_mnt/")
  ) {
    return false;
  }
  return true;
}

function isSafeLocalNamedVolume(doc, expectedName) {
  if (!doc || typeof doc !== "object") return false;
  if (doc.Name !== expectedName) return false;
  if (doc.Driver !== "local") return false;
  if (doc.Scope !== null && doc.Scope !== undefined && doc.Scope !== "local") return false;
  const opts = doc.Options;
  if (
    opts !== null &&
    opts !== undefined &&
    (typeof opts !== "object" || Array.isArray(opts) || Object.keys(opts).length > 0)
  ) {
    return false;
  }
  return isSafeDockerVolumeMountpoint(doc.Mountpoint);
}

export const DEFAULT_MAX_BUILT_VERSIONS = 3;
export const DEFAULT_MAX_BUILT_BYTES = 24 * 1024 ** 3; // 24 GiB (3 × ~6.1 GB + headroom)
export const DEFAULT_KEEP_DEV_IMAGES = 2;
export const DEFAULT_KEEP_BUILDKIT = "25GB";

export const SHARED_STORAGE_SCHEMA = "fullmag.shared-build-storage.v1";
export const VALID_SLOT_BACKEND_CONTAINER_RE =
  /^fullmag-worktree-valid-slot-[1-9][0-9]*-[0-9a-f]{16}-backend-1$/;
export const VALID_SLOT_IMAGE_TAG_RE =
  /^fullmag\/fullmag-worktree-valid-slot-[1-9][0-9]*-[0-9a-f]{16}-/;
export const DEV_BACKEND_IMAGE_RE =
  /^fullmag\/(?:development-backend|fullmag-worktree-valid-slot-[1-9][0-9]*-[0-9a-f]{16}-development-backend):inputs-[0-9a-f]+$/;
const SHA1_RE = /^[0-9a-f]{40}$/i;
const SHA256_RE = /^[0-9a-f]{64}$/i;
const KEEP_STORAGE_RE = /^[1-9][0-9]*(?:[KMGT]?B)$/i;
const NO_SUCH_CONTAINER_RE = /^(?:Error(?: response from daemon)?: )?No such (?:object|container): .+$/;

const RESOLVE_CONTEXT_PY = [
  "import json, os, pathlib, sys",
  "repo = pathlib.Path(sys.argv[1]).resolve()",
  "sys.path.insert(0, str(repo / 'scripts'))",
  "import fullmag_storage as fs",
  "import docker_backend_volume_cache as bvc",
  "import docker_shared_build_storage as sbs",
  "import docker_dev_defaults as ddd",
  "import docker_build_control as dbc",
  "layout = fs.resolve_layout(repo_root=repo)",
  "project_id = bvc._safe_project_id(layout)",
  "volumes = sbs.shared_volume_names(project_id)",
  "cuda_target = None",
  "try:",
  "    env = dict(os.environ)",
  "    configured = ddd.configured_toolchain_environment(repo)",
  "    if isinstance(configured, dict):",
  "        for k, v in configured.items():",
  "            if k not in env and isinstance(v, str):",
  "                env[k] = v",
  "    cuda_target = dbc._selected_dev_cuda_target(env)",
  "except Exception:",
  "    cuda_target = None",
  "print(json.dumps({'project_id': project_id, 'volumes': volumes, 'active_cuda_architectures': cuda_target}))",
].join("\n");

const SCAN_ARTIFACTS_PY = [
  "import datetime, json, os, pathlib, re, stat",
  "root = pathlib.Path('/opt/fullmag/shared-backend/artifacts')",
  "hex64 = re.compile(r'^[0-9a-f]{64}$')",
  "hex40 = re.compile(r'^[0-9a-f]{40}$')",
  "items = []",
  "if root.is_dir():",
  "    for entry in sorted(root.iterdir(), key=lambda p: p.name):",
  "        if not hex64.fullmatch(entry.name):",
  "            continue",
  "        try:",
  "            st = entry.lstat()",
  "            if stat.S_ISLNK(st.st_mode) or not stat.S_ISDIR(st.st_mode):",
  "                continue",
  "            mp = entry / 'manifest.json'",
  "            mst = mp.lstat()",
  "            if stat.S_ISLNK(mst.st_mode) or not stat.S_ISREG(mst.st_mode) or mst.st_size > 8 * 1024 * 1024:",
  "                continue",
  "            doc = json.loads(mp.read_bytes())",
  "            inp = doc.get('inputs') if isinstance(doc, dict) else None",
  "            rcp = doc.get('receipt') if isinstance(doc, dict) else None",
  "            if not isinstance(inp, dict) or not isinstance(rcp, dict) or rcp.get('state') != 'succeeded':",
  "                continue",
  "            sha = str(inp.get('resolved_commit') or '').strip().lower()",
  "            if not hex40.fullmatch(sha):",
  "                continue",
  "            build = inp.get('build') if isinstance(inp.get('build'), dict) else {}",
  "            native = inp.get('native_source_identity') if isinstance(inp.get('native_source_identity'), dict) else {}",
  "            arts = rcp.get('artifacts') if isinstance(rcp.get('artifacts'), list) else []",
  "            size_bytes = sum(int(a.get('size', 0)) for a in arts if isinstance(a, dict) and isinstance(a.get('size'), int))",
  "            built_at = datetime.datetime.fromtimestamp(st.st_mtime, datetime.timezone.utc).isoformat()",
  "            items.append({",
  "                'package_key': entry.name,",
  "                'commit_sha': sha,",
  "                'runtime_source_digest': inp.get('runtime_source_digest') if isinstance(inp.get('runtime_source_digest'), str) else None,",
  "                'source_dirty': bool(native.get('source_snapshot_dirty', False)),",
  "                'build_mode': str(build.get('mode') or 'cuda-fem-gpu'),",
  "                'cuda_architectures': build.get('cuda_architectures') if isinstance(build.get('cuda_architectures'), str) else None,",
  "                'size_bytes': max(0, size_bytes),",
  "                'built_at': built_at,",
  "            })",
  "        except Exception:",
  "            continue",
  "items.sort(key=lambda x: x['built_at'], reverse=True)",
  "print(json.dumps({'packages': items}))",
].join("\n");

const COLLECT_SHARED_STORE_PY = [
  "import json, os, pathlib, sys",
  "max_entries = int(sys.argv[1])",
  "max_bytes = int(sys.argv[2])",
  "try:",
  "    os.nice(19)",
  "except OSError:",
  "    pass",
  "root = pathlib.Path('/opt/fullmag/shared-backend')",
  "if not (root / 'artifacts').is_dir():",
  "    print(json.dumps({'state': 'empty', 'evicted': [], 'cache_logical_bytes': 0}))",
  "    sys.exit(0)",
  "sys.path.insert(0, '/opt/fullmag')",
  "import backend_shared_store as shared",
  "try:",
  "    res = shared.Store(root).collect(max_entries=max_entries, max_bytes=max_bytes)",
  "    print(json.dumps({'state': 'succeeded', **res}))",
  "except shared.StoreBusy as err:",
  "    print(json.dumps({'state': 'deferred-busy', 'reason': str(err), 'evicted': []}))",
  "    sys.exit(75)",
].join("\n");

export function resolveMaxBuiltVersions(raw) {
  const parsed = Number(raw);
  if (!Number.isFinite(parsed) || parsed < 1) return DEFAULT_MAX_BUILT_VERSIONS;
  return Math.min(8, Math.max(1, Math.trunc(parsed)));
}

export function resolveMaxBuiltBytes(raw) {
  const parsed = Number(raw);
  if (!Number.isFinite(parsed) || parsed < 1024 ** 3) return DEFAULT_MAX_BUILT_BYTES;
  return Math.trunc(parsed);
}

function defaultSleep(ms) {
  return new Promise((resolve) => {
    const t = setTimeout(resolve, ms);
    t.unref?.();
  });
}

function parseLastJsonLine(text) {
  const lines = String(text || "")
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean);
  for (let i = lines.length - 1; i >= 0; i -= 1) {
    try {
      const parsed = JSON.parse(lines[i]);
      if (parsed && typeof parsed === "object") return parsed;
    } catch {
      // Keep scanning backwards.
    }
  }
  return null;
}

/**
 * Resolves exact project-scoped shared Docker volume names and active station CUDA architecture
 * via existing Fullmag Python governance helpers (never guessing volume names or mountpoints).
 */
export async function resolveSharedStorageContext({
  mainRepo,
  execCommand = defaultBuildExecCommand,
}) {
  if (!mainRepo || !existsSync(path.join(mainRepo, "scripts", "docker_shared_build_storage.py"))) {
    throw new Error(
      `Katalog '${mainRepo}' nie zawiera scripts/docker_shared_build_storage.py (fail-closed).`,
    );
  }
  const res = await execCommand("python3", ["-B", "-c", RESOLVE_CONTEXT_PY, mainRepo], {
    cwd: mainRepo,
    timeoutMs: 15_000,
  });
  if (res.exitCode !== 0) {
    throw new Error(
      `Nie udało się ustalić współdzielonych wolumenów Fullmaga: ${(res.stderr || res.stdout).trim()}`,
    );
  }
  const parsed = parseLastJsonLine(res.stdout);
  if (!parsed || typeof parsed.project_id !== "string" || !parsed.volumes || typeof parsed.volumes !== "object") {
    throw new Error("Nieprawidłowa odpowiedź podczas wyznaczania kontekstu współdzielonych wolumenów.");
  }
  return {
    projectId: parsed.project_id,
    volumes: {
      packages: String(parsed.volumes.packages || ""),
      cargo: String(parsed.volumes.cargo || ""),
      pnpm: String(parsed.volumes.pnpm || ""),
    },
    activeCudaArchitectures:
      typeof parsed.active_cuda_architectures === "string" && parsed.active_cuda_architectures.trim()
        ? parsed.active_cuda_architectures.trim()
        : null,
  };
}

/**
 * Fail-closed check of existing project-scoped shared Docker volumes.
 * Returns `packagesVolumeValid: true` ONLY if the packages volume already exists locally and
 * carries exact `com.fullmag.shared-build-storage.*` ownership labels — preventing `docker run --mount`
 * from ever implicitly creating an unlabeled volume.
 */
export async function inspectSharedVolumes({ storageContext, execCommand = defaultBuildExecCommand }) {
  const listRes = await execCommand("docker", ["volume", "ls", "--format", "{{.Name}}"], {
    timeoutMs: 10_000,
  });
  const presentSet = new Set(
    listRes.exitCode === 0
      ? listRes.stdout
          .split(/\r?\n/)
          .map((l) => l.trim())
          .filter(Boolean)
      : [],
  );

  const roles = ["packages", "cargo", "pnpm"];
  const sharedVolumes = roles
    .filter((role) => Boolean(storageContext.volumes[role]))
    .map((role) => ({
      role,
      volume_name: storageContext.volumes[role],
      present: presentSet.has(storageContext.volumes[role]),
    }));

  const packagesVol = storageContext.volumes.packages;
  let packagesVolumeValid = false;
  if (packagesVol && presentSet.has(packagesVol)) {
    const inspRes = await execCommand("docker", ["volume", "inspect", packagesVol], {
      timeoutMs: 10_000,
    });
    if (inspRes.exitCode === 0) {
      try {
        const docs = JSON.parse(inspRes.stdout);
        const doc = Array.isArray(docs) && docs.length === 1 ? docs[0] : null;
        const labels = doc && typeof doc.Labels === "object" && doc.Labels ? doc.Labels : null;
        if (
          isSafeLocalNamedVolume(doc, packagesVol) &&
          labels &&
          labels["com.fullmag.shared-build-storage.schema"] === SHARED_STORAGE_SCHEMA &&
          labels["com.fullmag.shared-build-storage.volume-role"] === "packages" &&
          (!storageContext.projectId ||
            labels["com.fullmag.shared-build-storage.project-id"] === storageContext.projectId)
        ) {
          packagesVolumeValid = true;
        }
      } catch {
        packagesVolumeValid = false;
      }
    }
  }

  return { sharedVolumes, packagesVolumeValid };
}

/**
 * Finds a running, strictly allowlisted FullMagValid slot backend container
 * (`fullmag-worktree-valid-slot-<k>-<16hex>-backend-1`) to read `/opt/fullmag/shared-backend`
 * without spawning a helper container and without touching `fullmag-master-backend-1` or any
 * actively `leased` / `preparing` benchmark slot.
 */
export async function findRunningValidSlotBackendContainer({
  slots = [],
  execCommand = defaultBuildExecCommand,
}) {
  const psRes = await execCommand("docker", ["ps", "--filter", "status=running", "--format", "{{.Names}}"], {
    timeoutMs: 8_000,
  });
  if (psRes.exitCode !== 0) return null;
  const running = psRes.stdout
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((name) => VALID_SLOT_BACKEND_CONTAINER_RE.test(name));
  if (running.length === 0) return null;

  const knownSlots = Array.isArray(slots) ? slots.filter(Boolean) : [];
  if (knownSlots.length === 0) {
    return running[0] ?? null;
  }

  // Strictly prefer warm_idle slots and NEVER docker exec into leased / preparing benchmark containers.
  const idleProjects = new Set(
    knownSlots
      .filter((s) => s.state === "warm_idle" && typeof s.compose_project === "string")
      .map((s) => `${s.compose_project}-backend-1`),
  );
  const idleMatch = running.find((name) => idleProjects.has(name));
  return idleMatch ?? null;
}

/**
 * Resolves the newest local `fullmag/development-backend:inputs-*` (or slot-scoped equivalent)
 * image tag for hardened isolated helper execution.
 */
export async function findLocalDevBackendImage({ execCommand = defaultBuildExecCommand }) {
  const res = await execCommand(
    "docker",
    ["image", "ls", "--no-trunc", "--format", "{{.Repository}}:{{.Tag}}\t{{.CreatedAt}}"],
    { timeoutMs: 10_000 },
  );
  if (res.exitCode !== 0) return null;
  const candidates = [];
  for (const line of res.stdout.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    const [ref = "", created = ""] = trimmed.split("\t");
    if (!DEV_BACKEND_IMAGE_RE.test(ref)) continue;
    const isSharedDev = ref.startsWith("fullmag/development-backend:");
    candidates.push({ ref, created, isSharedDev });
  }
  candidates.sort((a, b) => {
    if (a.isSharedDev !== b.isSharedDev) return a.isSharedDev ? -1 : 1;
    return b.created.localeCompare(a.created);
  });
  return candidates[0]?.ref ?? null;
}

async function resolveCommitMeta({ mainRepo, commitSha, gitMetaCache, execCommand }) {
  if (gitMetaCache?.has(commitSha)) {
    return gitMetaCache.get(commitSha);
  }
  const res = await execCommand(
    "git",
    ["-C", mainRepo, "show", "-s", "--format=%cI\x1f%s", commitSha],
    { cwd: mainRepo, timeoutMs: 6_000, env: { GIT_OPTIONAL_LOCKS: "0" } },
  );
  let meta = { commit_date: null, commit_title: null };
  if (res.exitCode === 0 && res.stdout.trim()) {
    const [rawDate = "", rawTitle = ""] = res.stdout.trim().split("\x1f");
    meta = {
      commit_date: rawDate.trim() || null,
      commit_title: rawTitle.trim().slice(0, 240) || null,
    };
  }
  gitMetaCache?.set(commitSha, meta);
  return meta;
}

/**
 * Builds a complete read-only `NodeBuildInventorySnapshot` for Hub synchronization.
 */
export async function scanBuiltPackages({
  mainRepo,
  nodeId,
  slots = [],
  execCommand = defaultBuildExecCommand,
  diskProbe = null,
  maxBuiltVersions = DEFAULT_MAX_BUILT_VERSIONS,
  maxBuiltBytes = DEFAULT_MAX_BUILT_BYTES,
  gitMetaCache = new Map(),
  lastCleanup = null,
  storageContext = null,
  now = () => Date.now(),
}) {
  const ctx = storageContext ?? (await resolveSharedStorageContext({ mainRepo, execCommand }));
  const { sharedVolumes, packagesVolumeValid } = await inspectSharedVolumes({
    storageContext: ctx,
    execCommand,
  });

  let freeDiskBytes = null;
  let diskUsedPct = null;
  try {
    const disk = diskProbe ? await diskProbe() : await defaultDiskProbe(mainRepo);
    if (disk && typeof disk.freeBytes === "number" && Number.isFinite(disk.freeBytes)) {
      freeDiskBytes = Math.trunc(disk.freeBytes);
    }
    if (disk && typeof disk.usedPct === "number" && Number.isFinite(disk.usedPct)) {
      diskUsedPct = disk.usedPct;
    }
  } catch {
    // Best-effort disk telemetry.
  }

  let rawPackages = [];
  if (packagesVolumeValid) {
    let scanRes = null;
    const runningSlotBackend = await findRunningValidSlotBackendContainer({ slots, execCommand });
    if (runningSlotBackend) {
      scanRes = await execCommand(
        "docker",
        ["exec", runningSlotBackend, "/usr/local/bin/python3", "-B", "-c", SCAN_ARTIFACTS_PY],
        { cwd: mainRepo, timeoutMs: 25_000 },
      );
    } else {
      const devImage = await findLocalDevBackendImage({ execCommand });
      if (devImage) {
        scanRes = await execCommand(
          "docker",
          [
            "run",
            "--rm",
            "--user",
            "65532:65532",
            "--network",
            "none",
            "--read-only",
            "--cap-drop",
            "ALL",
            "--security-opt",
            "no-new-privileges:true",
            "--pids-limit",
            "64",
            "--memory",
            "256m",
            "-e",
            "NVIDIA_VISIBLE_DEVICES=void",
            "--mount",
            `type=volume,src=${ctx.volumes.packages},dst=/opt/fullmag/shared-backend,readonly,volume-nocopy`,
            "--entrypoint",
            "/usr/local/bin/python3",
            devImage,
            "-B",
            "-c",
            SCAN_ARTIFACTS_PY,
          ],
          { cwd: mainRepo, timeoutMs: 30_000 },
        );
      }
    }

    if (scanRes && scanRes.exitCode === 0) {
      const parsed = parseLastJsonLine(scanRes.stdout);
      if (parsed && Array.isArray(parsed.packages)) {
        rawPackages = parsed.packages;
      }
    }
  }

  const packages = [];
  for (const item of rawPackages) {
    if (!item || typeof item !== "object") continue;
    const pkgKey = typeof item.package_key === "string" ? item.package_key.trim().toLowerCase() : "";
    const commitSha = typeof item.commit_sha === "string" ? item.commit_sha.trim().toLowerCase() : "";
    if (!SHA256_RE.test(pkgKey) || !SHA1_RE.test(commitSha)) continue;
    const meta = await resolveCommitMeta({ mainRepo, commitSha, gitMetaCache, execCommand });
    const sourceDirty = Boolean(item.source_dirty);
    const cudaArch =
      typeof item.cuda_architectures === "string" && item.cuda_architectures.trim()
        ? item.cuda_architectures.trim()
        : null;
    const compatibleWithNode =
      !sourceDirty &&
      (ctx.activeCudaArchitectures ? cudaArch === ctx.activeCudaArchitectures : true);
    packages.push({
      node_id: nodeId,
      package_key: pkgKey,
      commit_sha: commitSha,
      commit_date: meta.commit_date,
      commit_title: meta.commit_title,
      runtime_source_digest:
        typeof item.runtime_source_digest === "string" && item.runtime_source_digest.trim()
          ? item.runtime_source_digest.trim().toLowerCase()
          : null,
      source_dirty: sourceDirty,
      build_mode:
        typeof item.build_mode === "string" && item.build_mode.trim()
          ? item.build_mode.trim()
          : "cuda-fem-gpu",
      cuda_architectures: cudaArch,
      compatible_with_node: compatibleWithNode,
      size_bytes:
        typeof item.size_bytes === "number" && Number.isFinite(item.size_bytes) && item.size_bytes >= 0
          ? Math.trunc(item.size_bytes)
          : 0,
      built_at:
        typeof item.built_at === "string" && item.built_at.trim()
          ? item.built_at.trim()
          : new Date(now()).toISOString(),
    });
  }
  packages.sort((a, b) => Date.parse(b.built_at) - Date.parse(a.built_at));

  const enrichedVolumes = sharedVolumes.map((vol) =>
    vol.role === "packages"
      ? {
          ...vol,
          retained_entries: packages.length,
          max_entries: maxBuiltVersions,
        }
      : vol,
  );

  return {
    node_id: nodeId,
    active_cuda_architectures: ctx.activeCudaArchitectures,
    max_built_versions: maxBuiltVersions,
    max_built_bytes: maxBuiltBytes,
    free_disk_bytes: freeDiskBytes,
    disk_used_pct: diskUsedPct,
    packages,
    shared_volumes: enrichedVolumes,
    last_cleanup: lastCleanup,
    updated_at: new Date(now()).toISOString(),
  };
}

/**
 * Fail-closed collection of image IDs (full `sha256:...`) referenced by any existing container.
 * Retries transient `No such container` races up to 3 times; throws on persistent failure.
 */
async function listInUseContainerImageIds(execCommand) {
  for (let attempt = 1; attempt <= 3; attempt += 1) {
    const psRes = await execCommand("docker", ["ps", "-aq"], { timeoutMs: 10_000 });
    if (psRes.exitCode !== 0) {
      throw new Error(`docker ps -aq failed: ${(psRes.stderr || psRes.stdout).trim()}`);
    }
    const ids = psRes.stdout
      .split(/\r?\n/)
      .map((l) => l.trim())
      .filter(Boolean);
    if (ids.length === 0) return new Set();

    const inspRes = await execCommand("docker", ["inspect", "--format", "{{.Image}}", ...ids], {
      timeoutMs: 15_000,
    });
    if (inspRes.exitCode === 0) {
      return new Set(
        inspRes.stdout
          .split(/\r?\n/)
          .map((l) => l.trim())
          .filter(Boolean),
      );
    }
    const errLines = inspRes.stderr
      .split(/\r?\n/)
      .map((l) => l.trim())
      .filter(Boolean);
    if (attempt < 3 && errLines.length > 0 && errLines.every((l) => NO_SUCH_CONTAINER_RE.test(l))) {
      continue;
    }
    throw new Error(`docker inspect container images failed: ${(inspRes.stderr || inspRes.stdout).trim()}`);
  }
  throw new Error("docker inspect container images failed after retries");
}

/**
 * Executes the 4-step safe post-build cleanup while strictly preserving shared caches
 * (`fullmag-shared-cargo-v1`, `fullmag-shared-pnpm-v1`, newest `maxBuiltVersions` packages,
 * and 2 newest `fullmag/development-*:inputs-*` toolchain tags).
 */
export async function runPostBuildCleanup({
  mainRepo,
  nodeId,
  slots = [],
  getSlots = null,
  trigger = "post_build",
  maxBuiltVersions = DEFAULT_MAX_BUILT_VERSIONS,
  maxBuiltBytes = DEFAULT_MAX_BUILT_BYTES,
  keepDevImages = DEFAULT_KEEP_DEV_IMAGES,
  keepBuildkit = DEFAULT_KEEP_BUILDKIT,
  execCommand = defaultBuildExecCommand,
  diskProbe = null,
  gitMetaCache = new Map(),
  storageContext = null,
  sleep = defaultSleep,
  retryDelaysMs = [10_000, 10_000],
  now = () => Date.now(),
}) {
  const readCurrentSlots = () => {
    try {
      const live = typeof getSlots === "function" ? getSlots() : slots;
      return Array.isArray(live) ? live : [];
    } catch {
      return Array.isArray(slots) ? slots : [];
    }
  };
  const safeMaxVersions = resolveMaxBuiltVersions(maxBuiltVersions);
  const safeMaxBytes = resolveMaxBuiltBytes(maxBuiltBytes);
  const safeKeepImages = Math.max(1, Math.min(8, Math.trunc(Number(keepDevImages) || DEFAULT_KEEP_DEV_IMAGES)));
  const safeKeepBuildkit = KEEP_STORAGE_RE.test(String(keepBuildkit || ""))
    ? String(keepBuildkit)
    : DEFAULT_KEEP_BUILDKIT;

  let freeDiskBefore = null;
  try {
    const disk = diskProbe ? await diskProbe() : await defaultDiskProbe(mainRepo);
    if (disk && typeof disk.freeBytes === "number" && Number.isFinite(disk.freeBytes)) {
      freeDiskBefore = Math.trunc(disk.freeBytes);
    }
  } catch {
    // Best-effort.
  }

  const errors = [];
  const evictedPackageKeys = [];
  const removedDevTags = [];
  const removedSlotImages = [];
  let buildkitSummary = null;
  let sharedStoreDeferredBusy = false;
  let stepsSucceeded = 0;

  let ctx = storageContext;
  if (!ctx) {
    try {
      ctx = await resolveSharedStorageContext({ mainRepo, execCommand });
    } catch (err) {
      errors.push(err instanceof Error ? err.message : String(err));
    }
  }

  // Step 1: Trim fullmag-shared-packages-v1/artifacts to maxBuiltVersions via official Store.collect under .gc.lock
  if (ctx) {
    const { packagesVolumeValid } = await inspectSharedVolumes({
      storageContext: ctx,
      execCommand,
    });
    if (packagesVolumeValid) {
      const devImage = await findLocalDevBackendImage({ execCommand });
      const fallbackSlotBackend = devImage
        ? null
        : await findRunningValidSlotBackendContainer({ slots: readCurrentSlots(), execCommand });

      if (!devImage && !fallbackSlotBackend) {
        errors.push("Brak lokalnego obrazu fullmag/development-backend ani kontenera slotu do przycięcia pakietów.");
      } else {
        const attempts = 1 + (Array.isArray(retryDelaysMs) ? retryDelaysMs.length : 0);
        for (let i = 0; i < attempts; i += 1) {
          const collectRes = devImage
            ? await execCommand(
                "docker",
                [
                  "run",
                  "--rm",
                  "--user",
                  "65532:65532",
                  "--network",
                  "none",
                  "--read-only",
                  "--cap-drop",
                  "ALL",
                  "--security-opt",
                  "no-new-privileges:true",
                  "--pids-limit",
                  "64",
                  "--memory",
                  "256m",
                  "-e",
                  "NVIDIA_VISIBLE_DEVICES=void",
                  "--mount",
                  `type=volume,src=${ctx.volumes.packages},dst=/opt/fullmag/shared-backend,volume-nocopy`,
                  "--entrypoint",
                  "/usr/local/bin/python3",
                  devImage,
                  "-B",
                  "-c",
                  COLLECT_SHARED_STORE_PY,
                  String(safeMaxVersions),
                  String(safeMaxBytes),
                ],
                { cwd: mainRepo, timeoutMs: 420_000 },
              )
            : await execCommand(
                "docker",
                [
                  "exec",
                  fallbackSlotBackend,
                  "/usr/local/bin/python3",
                  "-B",
                  "-c",
                  COLLECT_SHARED_STORE_PY,
                  String(safeMaxVersions),
                  String(safeMaxBytes),
                ],
                { cwd: mainRepo, timeoutMs: 420_000 },
              );

          const parsed = parseLastJsonLine(collectRes.stdout);
          const isBusy = collectRes.exitCode === 75 || parsed?.state === "deferred-busy";
          if (isBusy) {
            if (i + 1 < attempts) {
              const delay = Number(retryDelaysMs[i] ?? 10_000);
              if (delay > 0) await sleep(delay);
              continue;
            }
            sharedStoreDeferredBusy = true;
            break;
          }
          if (collectRes.exitCode === 0 && parsed && (parsed.state === "succeeded" || parsed.state === "empty")) {
            if (Array.isArray(parsed.evicted)) {
              for (const key of parsed.evicted) {
                if (typeof key === "string" && key.trim()) evictedPackageKeys.push(key.trim());
              }
            }
            stepsSucceeded += 1;
            break;
          }
          errors.push(
            `Store.collect zakończył się błędem (kod ${collectRes.exitCode}): ${(collectRes.stderr || collectRes.stdout).trim().slice(0, 400)}`,
          );
          break;
        }
      }
    }
  }

  // Step 2: Trim old fullmag/development-*:inputs-* tags (keep newest N) and cap BuildKit cache
  const trimRes = await execCommand(
    "python3",
    [
      "-B",
      "scripts/worktree_lifecycle.py",
      "trim-cache",
      "--repo-root",
      mainRepo,
      "--apply",
      "--keep-images",
      String(safeKeepImages),
      "--keep-buildkit",
      safeKeepBuildkit,
    ],
    { cwd: mainRepo, timeoutMs: 360_000 },
  );
  if (trimRes.exitCode === 0) {
    stepsSucceeded += 1;
    const parsedTrim = parseLastJsonLine(trimRes.stdout);
    if (parsedTrim) {
      if (Array.isArray(parsedTrim.removed_dev_tags)) {
        for (const tag of parsedTrim.removed_dev_tags) {
          if (typeof tag === "string" && tag.trim()) removedDevTags.push(tag.trim());
        }
      }
      if (typeof parsedTrim.buildkit_prune_summary === "string" && parsedTrim.buildkit_prune_summary.trim()) {
        buildkitSummary = parsedTrim.buildkit_prune_summary.trim().slice(0, 1000);
      }
      if (Array.isArray(parsedTrim.errors)) {
        for (const e of parsedTrim.errors) {
          if (typeof e === "string" && e.trim()) errors.push(`trim-cache: ${e.trim()}`);
        }
      }
    }
  } else {
    errors.push(
      `worktree_lifecycle.py trim-cache zakończył się kodem ${trimRes.exitCode}: ${(trimRes.stderr || trimRes.stdout).trim().slice(0, 400)}`,
    );
  }

  // Step 3: Fail-closed removal of unused private valid-slot-* image tags (never foreign worktrees, never --force)
  try {
    const inUseImageIds = await listInUseContainerImageIds(execCommand);
    const computeProtectedPrefixes = () =>
      readCurrentSlots()
        .filter((s) => s && (s.state === "preparing" || s.state === "promoting_frontend"))
        .map((s) => `fullmag/${s.compose_project}-`);
    const protectedPrefixes = computeProtectedPrefixes();

    const imgLsRes = await execCommand(
      "docker",
      ["image", "ls", "--no-trunc", "--format", "{{.ID}}\t{{.Repository}}:{{.Tag}}"],
      { timeoutMs: 15_000 },
    );
    if (imgLsRes.exitCode !== 0) {
      throw new Error(`docker image ls failed: ${(imgLsRes.stderr || imgLsRes.stdout).trim()}`);
    }
    const candidates = [];
    for (const line of imgLsRes.stdout.split(/\r?\n/)) {
      const trimmed = line.trim();
      if (!trimmed) continue;
      const [imgId = "", ref = ""] = trimmed.split("\t");
      if (!imgId || !ref || ref.endsWith(":<none>")) continue;
      if (!VALID_SLOT_IMAGE_TAG_RE.test(ref)) continue;
      if (inUseImageIds.has(imgId)) continue;
      if (protectedPrefixes.some((prefix) => ref.startsWith(prefix))) continue;
      candidates.push(ref);
    }
    for (const ref of candidates) {
      // Re-check live slot state right before every `docker image rm` so a concurrent build_up
      // transitioning a slot to preparing/promoting_frontend can never lose its image.
      if (computeProtectedPrefixes().some((prefix) => ref.startsWith(prefix))) {
        continue;
      }
      const rmRes = await execCommand("docker", ["image", "rm", ref], { timeoutMs: 30_000 });
      if (rmRes.exitCode === 0) {
        removedSlotImages.push(ref);
      } else {
        errors.push(`docker image rm ${ref}: ${(rmRes.stderr || rmRes.stdout).trim().slice(0, 240)}`);
      }
    }
    stepsSucceeded += 1;
  } catch (err) {
    // Fail-closed: if container inspection failed, remove zero slot images.
    errors.push(`slot-image-cleanup (fail-closed): ${err instanceof Error ? err.message : String(err)}`);
  }

  // Step 4: Re-scan inventory & assemble cleanup report
  let freeDiskAfter = null;
  try {
    const disk = diskProbe ? await diskProbe() : await defaultDiskProbe(mainRepo);
    if (disk && typeof disk.freeBytes === "number" && Number.isFinite(disk.freeBytes)) {
      freeDiskAfter = Math.trunc(disk.freeBytes);
    }
  } catch {
    // Best-effort.
  }

  const interimInventory = ctx
    ? await scanBuiltPackages({
        mainRepo,
        nodeId,
        slots: readCurrentSlots(),
        execCommand,
        diskProbe,
        maxBuiltVersions: safeMaxVersions,
        maxBuiltBytes: safeMaxBytes,
        gitMetaCache,
        lastCleanup: null,
        storageContext: ctx,
        now,
      })
    : null;

  const status =
    sharedStoreDeferredBusy && errors.length === 0
      ? "deferred_busy"
      : errors.length === 0
        ? "succeeded"
        : stepsSucceeded > 0
          ? "partial"
          : "failed";

  const report = {
    ran_at: new Date(now()).toISOString(),
    trigger: trigger === "manual" ? "manual" : "post_build",
    status,
    max_built_versions: safeMaxVersions,
    kept_built_versions: interimInventory ? interimInventory.packages.length : 0,
    evicted_package_keys: evictedPackageKeys,
    removed_dev_tags: removedDevTags,
    removed_slot_images: removedSlotImages,
    buildkit_summary: buildkitSummary,
    free_disk_bytes_before: freeDiskBefore,
    free_disk_bytes_after: freeDiskAfter,
    errors,
  };

  const inventory = interimInventory
    ? { ...interimInventory, last_cleanup: report }
    : {
        node_id: nodeId,
        active_cuda_architectures: null,
        max_built_versions: safeMaxVersions,
        max_built_bytes: safeMaxBytes,
        free_disk_bytes: freeDiskAfter,
        disk_used_pct: null,
        packages: [],
        shared_volumes: [],
        last_cleanup: report,
        updated_at: report.ran_at,
      };

  return { report, inventory };
}
