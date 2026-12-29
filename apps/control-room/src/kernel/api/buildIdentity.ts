export interface ApiBuildIdentity {
  readonly gitCommit: string | null;
  readonly builtAtUtc: string | null;
  readonly sourceSnapshot: string | null;
  readonly worktreeState: string | null;
}

function record(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function hex(value: unknown, pattern: RegExp): string | null {
  return typeof value === "string" && pattern.test(value) ? value : null;
}

function utc(value: unknown): string | null {
  if (typeof value !== "string" || !/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z$/.test(value))
    return null;
  const time = Date.parse(value);
  return Number.isFinite(time) && new Date(time).toISOString().slice(0, 19) === value.slice(0, 19)
    ? value
    : null;
}

/** Read the extension from the connected server, never the generated schema bundled with the client. */
export function parseBuildIdentity(document: unknown): ApiBuildIdentity | null {
  const identity = record(record(document)?.["x-fullmag-build-identity"]);
  if (!identity) return null;
  const gitCommit = hex(identity.git_commit, /^[a-f0-9]{7,64}$/i);
  const builtAtUtc = utc(identity.built_at_utc);
  const sourceSnapshot = hex(identity.source_snapshot_sha256, /^[a-f0-9]{64}$/i);
  const state = identity.worktree_state;
  const worktreeState = state === "clean" || state === "dirty" ? state : null;
  return gitCommit || builtAtUtc || sourceSnapshot
    ? { gitCommit, builtAtUtc, sourceSnapshot, worktreeState }
    : null;
}
