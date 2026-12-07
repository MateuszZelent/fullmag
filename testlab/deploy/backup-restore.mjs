#!/usr/bin/env node
/**
 * Stage 4 Backup & Clean Restore Utility for TestLab (SQLite WAL + packages + artifacts).
 *
 * Usage:
 *   node deploy/backup-restore.mjs backup  --db <sqlite> --artifacts <dir> --out <backup-dir>
 *   node deploy/backup-restore.mjs restore --backup <backup-dir> --db <sqlite> --artifacts <dir>
 */
import { createHash } from "node:crypto";
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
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

const args = parseArgs(process.argv.slice(2));

if (args.cmd === "backup") {
  const dbPath = path.resolve(args.db || "/var/lib/testlab/db/testlab.sqlite");
  const artifactsDir = path.resolve(args.artifacts || "/var/lib/testlab/artifacts");
  const outDir = path.resolve(args.out || `./testlab-backup-${Date.now()}`);
  mkdirSync(outDir, { recursive: true });

  const dbDest = path.join(outDir, "testlab.sqlite");
  if (existsSync(dbDest)) rmSync(dbDest, { force: true });

  const db = new DatabaseSync(dbPath);
  try {
    db.exec(`VACUUM INTO '${dbDest.replace(/'/g, "''")}';`);
  } finally {
    db.close();
  }

  const artDest = path.join(outDir, "artifacts");
  if (existsSync(artifactsDir)) {
    cpSync(artifactsDir, artDest, { recursive: true });
  } else {
    mkdirSync(artDest, { recursive: true });
  }

  const manifest = {
    schema: "testlab.backup.v1",
    created_at: new Date().toISOString(),
    sqlite_sha256: sha256File(dbDest),
    sqlite_bytes: readFileSync(dbDest).length,
  };
  writeFileSync(path.join(outDir, "backup-manifest.json"), JSON.stringify(manifest, null, 2), "utf8");
  console.log(JSON.stringify({ status: "ok", action: "backup", outDir, ...manifest }, null, 2));
} else if (args.cmd === "restore") {
  const backupDir = path.resolve(args.backup || "");
  const dbDest = path.resolve(args.db || "");
  const artifactsDest = path.resolve(args.artifacts || "");
  if (!backupDir || !dbDest || !artifactsDest) {
    console.error("Usage: restore --backup <dir> --db <sqlite> --artifacts <dir>");
    process.exit(2);
  }
  const manifest = JSON.parse(readFileSync(path.join(backupDir, "backup-manifest.json"), "utf8"));
  const dbSrc = path.join(backupDir, "testlab.sqlite");
  const actualSha = sha256File(dbSrc);
  if (actualSha !== manifest.sqlite_sha256) {
    throw new Error(`Backup checksum mismatch: expected ${manifest.sqlite_sha256}, got ${actualSha}`);
  }
  mkdirSync(path.dirname(dbDest), { recursive: true });
  for (const suffix of ["", "-wal", "-shm"]) {
    if (existsSync(`${dbDest}${suffix}`)) rmSync(`${dbDest}${suffix}`, { force: true });
  }
  cpSync(dbSrc, dbDest);
  rmSync(artifactsDest, { recursive: true, force: true });
  cpSync(path.join(backupDir, "artifacts"), artifactsDest, { recursive: true });

  // Verify restored SQLite integrity
  const checkDb = new DatabaseSync(dbDest);
  try {
    const integrity = checkDb.prepare("PRAGMA integrity_check;").get();
    const counts = checkDb.prepare("SELECT COUNT(*) AS scenarios FROM scenarios").get();
    console.log(
      JSON.stringify({ status: "ok", action: "restore", integrity, counts, sqlite_sha256: actualSha }, null, 2),
    );
  } finally {
    checkDb.close();
  }
} else {
  console.error("Commands: backup | restore");
  process.exit(2);
}
