#!/usr/bin/env node
/**
 * FullMagValid v4 Backup & Atomic Disaster Recovery Utility (SQLite WAL + packages + artifacts).
 *
 * Usage:
 *   node deploy/backup-restore.mjs backup  --db <sqlite> --artifacts <dir> --out <backup-dir>
 *   node deploy/backup-restore.mjs restore --backup <backup-dir> --db <sqlite> --artifacts <dir>
 */
import { createHash } from "node:crypto";
import {
  cpSync,
  existsSync,
  lstatSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";

function parseArgs(argv) {
  const out = { cmd: argv[0] || "" };
  for (let i = 1; i < argv.length; i += 1) {
    const a = argv[i];
    if (a.startsWith("--") && argv[i + 1]) {
      out[a.slice(2)] = argv[i + 1];
      i += 1;
    }
  }
  return out;
}

function sha256File(filePath) {
  return createHash("sha256").update(readFileSync(filePath)).digest("hex");
}

function isSafeRelativePosixPath(relPath) {
  if (typeof relPath !== "string" || !relPath || relPath.startsWith("/") || relPath.includes("\\") || relPath.includes("\0")) {
    return false;
  }
  return relPath.split("/").every((seg) => seg.length > 0 && seg !== "." && seg !== "..");
}

function computeArtifactsSha256Map(rootDir) {
  /** @type {Record<string, string>} */
  const entries = {};
  if (!existsSync(rootDir)) {
    return entries;
  }
  const relFiles = [];
  function walk(currentDir) {
    for (const dirent of readdirSync(currentDir, { withFileTypes: true })) {
      const fullPath = path.join(currentDir, dirent.name);
      const st = lstatSync(fullPath);
      if (st.isSymbolicLink()) {
        throw new Error(`Refusing symbolic link inside backup artifacts tree: '${fullPath}'`);
      }
      if (st.isDirectory()) {
        walk(fullPath);
      } else if (st.isFile()) {
        const rel = path.relative(rootDir, fullPath).split(path.sep).join("/");
        relFiles.push({ rel, fullPath });
      }
    }
  }
  walk(rootDir);
  relFiles.sort((a, b) => a.rel.localeCompare(b.rel));
  for (const item of relFiles) {
    entries[item.rel] = sha256File(item.fullPath);
  }
  return entries;
}

function isPidAlive(pid) {
  if (!Number.isInteger(pid) || pid <= 0) {
    return false;
  }
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    return Boolean(err && typeof err === "object" && "code" in err && err.code === "EPERM");
  }
}

function assertNoLiveServerLock(dbDest) {
  const lockPath = `${dbDest}.server.lock`;
  if (!existsSync(lockPath)) {
    return;
  }
  let parsed;
  try {
    parsed = JSON.parse(readFileSync(lockPath, "utf8"));
  } catch {
    throw new Error(
      `Refusing restore: active or unreadable server lock file exists at '${lockPath}'. Stop FullMagValid-Server first.`,
    );
  }
  if (!parsed || typeof parsed !== "object") {
    throw new Error(`Refusing restore: invalid server lock file '${lockPath}'.`);
  }
  const remoteHost =
    typeof parsed.hostname === "string" && parsed.hostname.trim().length > 0
      ? parsed.hostname.trim()
      : null;
  if (remoteHost && remoteHost.toLowerCase() !== os.hostname().toLowerCase()) {
    throw new Error(
      `Refusing restore: server lock '${lockPath}' is held by remote host '${remoteHost}'.`,
    );
  }
  const pid = Number(parsed.pid);
  if (!Number.isInteger(pid) || pid <= 0) {
    throw new Error(`Refusing restore: server lock '${lockPath}' lacks a valid PID.`);
  }
  if (isPidAlive(pid)) {
    throw new Error(
      `Refusing restore: live FullMagValid Hub server (PID ${pid}) holds '${lockPath}'. Stop FullMagValid-Server before running restore.`,
    );
  }
  // Reclaim stale lock file left behind by a dead local PID.
  rmSync(lockPath, { force: true });
}

function assertSqliteNotExclusivelyLocked(dbDest) {
  if (!existsSync(dbDest)) {
    return;
  }
  const probeDb = new DatabaseSync(dbDest, { timeout: 0 });
  try {
    probeDb.exec("BEGIN EXCLUSIVE; ROLLBACK;");
  } catch (err) {
    const detail = err instanceof Error ? err.message : String(err);
    throw new Error(
      `Refusing restore: SQLite database '${dbDest}' is actively locked by another process (${detail}).`,
    );
  } finally {
    probeDb.close();
  }
}

function verifyArtifactsAgainstManifest(artifactsRoot, expectedMap) {
  if (!expectedMap || typeof expectedMap !== "object" || Array.isArray(expectedMap)) {
    throw new Error("Backup manifest is missing a valid 'artifacts_sha256' object.");
  }
  const rootResolved = path.resolve(artifactsRoot);
  const expectedEntries = Object.entries(expectedMap);
  for (const [relPath, expectedSha] of expectedEntries) {
    if (!isSafeRelativePosixPath(relPath)) {
      throw new Error(`Unsafe artifact path in backup manifest: '${relPath}'`);
    }
    const candidate = path.resolve(rootResolved, ...relPath.split("/"));
    if (candidate !== rootResolved && !candidate.startsWith(`${rootResolved}${path.sep}`)) {
      throw new Error(`Artifact path escapes backup artifacts directory: '${relPath}'`);
    }
    if (!existsSync(candidate) || !lstatSync(candidate).isFile()) {
      throw new Error(`Missing artifact file in backup: '${relPath}'`);
    }
    const actualSha = sha256File(candidate);
    if (typeof expectedSha !== "string" || actualSha !== expectedSha.toLowerCase()) {
      throw new Error(
        `Artifact SHA-256 mismatch for '${relPath}': expected ${String(expectedSha)}, got ${actualSha}`,
      );
    }
  }

  const actualMap = computeArtifactsSha256Map(rootResolved);
  const actualKeys = Object.keys(actualMap);
  if (actualKeys.length !== expectedEntries.length) {
    const unexpected = actualKeys.filter((k) => !(k in expectedMap));
    throw new Error(
      `Unexpected unlisted artifact file(s) in backup directory: ${unexpected.join(", ") || "count mismatch"}`,
    );
  }
}

const args = parseArgs(process.argv.slice(2));

if (args.cmd === "backup") {
  const dbPath = path.resolve(args.db || "/var/lib/testlab/db/testlab.sqlite");
  const artifactsDir = path.resolve(args.artifacts || "/var/lib/testlab/artifacts");
  const outDir = path.resolve(args.out || `./testlab-backup-${Date.now()}`);
  mkdirSync(outDir, { recursive: true });

  const dbDest = path.join(outDir, "testlab.sqlite");
  if (existsSync(dbDest)) rmSync(dbDest, { force: true });

  const db = new DatabaseSync(dbPath, { timeout: 10000 });
  try {
    db.exec(`VACUUM INTO '${dbDest.replace(/'/g, "''")}';`);
  } finally {
    db.close();
  }

  const artDest = path.join(outDir, "artifacts");
  if (existsSync(artDest)) {
    rmSync(artDest, { recursive: true, force: true });
  }
  if (existsSync(artifactsDir)) {
    cpSync(artifactsDir, artDest, { recursive: true });
  } else {
    mkdirSync(artDest, { recursive: true });
  }

  const artifactsSha256 = computeArtifactsSha256Map(artDest);
  const manifest = {
    schema: "testlab.backup.v1",
    created_at: new Date().toISOString(),
    sqlite_sha256: sha256File(dbDest),
    sqlite_bytes: readFileSync(dbDest).length,
    artifacts_file_count: Object.keys(artifactsSha256).length,
    artifacts_sha256: artifactsSha256,
  };
  writeFileSync(path.join(outDir, "backup-manifest.json"), JSON.stringify(manifest, null, 2), "utf8");
  console.log(JSON.stringify({ status: "ok", action: "backup", outDir, ...manifest }, null, 2));
} else if (args.cmd === "restore") {
  const rawBackup = args.backup || "";
  const rawDb = args.db || "";
  const rawArtifacts = args.artifacts || "";
  if (!rawBackup || !rawDb || !rawArtifacts) {
    console.error("Usage: restore --backup <dir> --db <sqlite> --artifacts <dir>");
    process.exit(2);
  }
  const backupDir = path.resolve(rawBackup);
  const dbDest = path.resolve(rawDb);
  const artifactsDest = path.resolve(rawArtifacts);

  // 1. Refuse restore while live server process or active SQLite lock holds dbDest
  assertNoLiveServerLock(dbDest);
  assertSqliteNotExclusivelyLocked(dbDest);

  // 2. Verify SQLite SHA-256 and per-file artifacts_sha256 BEFORE staging or mutating destinations
  const manifest = JSON.parse(readFileSync(path.join(backupDir, "backup-manifest.json"), "utf8"));
  const dbSrc = path.join(backupDir, "testlab.sqlite");
  if (!existsSync(dbSrc)) {
    throw new Error(`Missing SQLite snapshot '${dbSrc}' in backup.`);
  }
  const actualSha = sha256File(dbSrc);
  if (actualSha !== manifest.sqlite_sha256) {
    throw new Error(`Backup checksum mismatch: expected ${manifest.sqlite_sha256}, got ${actualSha}`);
  }

  const backupArtifactsDir = path.join(backupDir, "artifacts");
  verifyArtifactsAgainstManifest(backupArtifactsDir, manifest.artifacts_sha256);

  // 3. Stage artifacts into ${artifactsDest}.staging-${process.pid} and SQLite into ${dbDest}.staging-${process.pid}
  const stagingArtifactsDir = `${artifactsDest}.staging-${process.pid}`;
  const prevArtifactsDir = `${artifactsDest}.prev-${process.pid}`;
  const stagingDbPath = `${dbDest}.staging-${process.pid}`;

  rmSync(stagingArtifactsDir, { recursive: true, force: true });
  rmSync(prevArtifactsDir, { recursive: true, force: true });
  rmSync(stagingDbPath, { force: true });

  try {
    mkdirSync(path.dirname(artifactsDest), { recursive: true });
    mkdirSync(path.dirname(dbDest), { recursive: true });

    if (existsSync(backupArtifactsDir)) {
      cpSync(backupArtifactsDir, stagingArtifactsDir, { recursive: true });
    } else {
      mkdirSync(stagingArtifactsDir, { recursive: true });
    }
    verifyArtifactsAgainstManifest(stagingArtifactsDir, manifest.artifacts_sha256);

    cpSync(dbSrc, stagingDbPath);
    const stageCheckDb = new DatabaseSync(stagingDbPath, { readOnly: true });
    try {
      const stageIntegrity = stageCheckDb.prepare("PRAGMA integrity_check;").get();
      if (!stageIntegrity || stageIntegrity.integrity_check !== "ok") {
        throw new Error(`Staged SQLite integrity_check failed: ${JSON.stringify(stageIntegrity)}`);
      }
    } finally {
      stageCheckDb.close();
    }

    // Re-check live server lock right before atomic swap
    assertNoLiveServerLock(dbDest);

    // 4. Atomic swap of artifacts directory via renameSync
    const hadExistingArtifacts = existsSync(artifactsDest);
    if (hadExistingArtifacts) {
      renameSync(artifactsDest, prevArtifactsDir);
    }
    try {
      renameSync(stagingArtifactsDir, artifactsDest);
    } catch (swapErr) {
      if (hadExistingArtifacts && existsSync(prevArtifactsDir) && !existsSync(artifactsDest)) {
        renameSync(prevArtifactsDir, artifactsDest);
      }
      throw swapErr;
    }

    // 5. Purge -wal / -shm / -journal and atomically swap SQLite file (rolling back artifactsDest if DB swap throws)
    try {
      for (const suffix of ["-wal", "-shm", "-journal"]) {
        if (existsSync(`${dbDest}${suffix}`)) {
          rmSync(`${dbDest}${suffix}`, { force: true });
        }
      }
      renameSync(stagingDbPath, dbDest);
      for (const suffix of ["-wal", "-shm", "-journal"]) {
        if (existsSync(`${dbDest}${suffix}`)) {
          rmSync(`${dbDest}${suffix}`, { force: true });
        }
      }
    } catch (dbSwapErr) {
      if (hadExistingArtifacts && existsSync(prevArtifactsDir)) {
        rmSync(artifactsDest, { recursive: true, force: true });
        renameSync(prevArtifactsDir, artifactsDest);
      }
      throw dbSwapErr;
    }
    rmSync(prevArtifactsDir, { recursive: true, force: true });

    // 6. Verify restored SQLite integrity read-only (does not recreate -wal/-shm)
    const checkDb = new DatabaseSync(dbDest, { readOnly: true });
    try {
      const integrity = checkDb.prepare("PRAGMA integrity_check;").get();
      if (!integrity || integrity.integrity_check !== "ok") {
        throw new Error(`Restored SQLite integrity_check failed: ${JSON.stringify(integrity)}`);
      }
      const counts = checkDb.prepare("SELECT COUNT(*) AS scenarios FROM scenarios").get();
      console.log(
        JSON.stringify(
          {
            status: "ok",
            action: "restore",
            integrity,
            counts,
            sqlite_sha256: actualSha,
            artifacts_verified: Object.keys(manifest.artifacts_sha256 ?? {}).length,
          },
          null,
          2,
        ),
      );
    } finally {
      checkDb.close();
    }
  } finally {
    if (existsSync(stagingArtifactsDir)) {
      rmSync(stagingArtifactsDir, { recursive: true, force: true });
    }
    if (existsSync(stagingDbPath)) {
      rmSync(stagingDbPath, { force: true });
    }
  }
} else {
  console.error("Commands: backup | restore");
  process.exit(2);
}
