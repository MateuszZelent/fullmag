import type { DatabaseSync } from "node:sqlite";

export interface ActivityTouchFlushResult {
  readonly sessionsUpdated: number;
  readonly tokensUpdated: number;
}

export interface ActivityTouchBufferOptions {
  readonly flushIntervalMs?: number;
  readonly runInTransaction?: <T>(fn: () => T) => T;
}

/**
 * Buffers high-frequency `user_sessions.last_seen_at` and `api_tokens.last_used_at`
 * updates in memory and flushes them in a single SQLite `BEGIN IMMEDIATE ... COMMIT`
 * transaction every 60 seconds (and automatically on `close()`).
 */
export class ActivityTouchBuffer {
  private readonly db: DatabaseSync;
  private readonly runInTx: <T>(fn: () => T) => T;
  private readonly pendingSessions = new Map<string, string>();
  private readonly pendingTokens = new Map<string, string>();
  private timer: ReturnType<typeof setInterval> | null = null;
  private closed = false;

  constructor(db: DatabaseSync, options?: ActivityTouchBufferOptions) {
    this.db = db;
    this.runInTx =
      options?.runInTransaction ??
      (<T>(fn: () => T): T => {
        this.db.exec("BEGIN IMMEDIATE;");
        try {
          const out = fn();
          this.db.exec("COMMIT;");
          return out;
        } catch (err) {
          try {
            this.db.exec("ROLLBACK;");
          } catch {
            // Ignore rollback error when transaction is already aborted.
          }
          throw err;
        }
      });

    const intervalMs =
      typeof options?.flushIntervalMs === "number" &&
      Number.isFinite(options.flushIntervalMs) &&
      options.flushIntervalMs > 0
        ? Math.floor(options.flushIntervalMs)
        : 60_000;

    this.timer = setInterval(() => {
      try {
        this.flushNow();
      } catch {
        // Defer retry to next interval or close() if SQLite is momentarily busy.
      }
    }, intervalMs);
    this.timer.unref();
  }

  recordSessionSeen(sessionId: string, seenAtIso: string): void {
    if (this.closed || !sessionId || !seenAtIso) return;
    const prev = this.pendingSessions.get(sessionId);
    if (!prev || seenAtIso >= prev) {
      this.pendingSessions.set(sessionId, seenAtIso);
    }
  }

  recordTokenUsed(tokenId: string, usedAtIso: string): void {
    if (this.closed || !tokenId || !usedAtIso) return;
    const prev = this.pendingTokens.get(tokenId);
    if (!prev || usedAtIso >= prev) {
      this.pendingTokens.set(tokenId, usedAtIso);
    }
  }

  getPendingSessionTouch(sessionId: string): string | undefined {
    return this.pendingSessions.get(sessionId);
  }

  getPendingTokenTouch(tokenId: string): string | undefined {
    return this.pendingTokens.get(tokenId);
  }

  flushNow(): ActivityTouchFlushResult {
    if (this.closed || (this.pendingSessions.size === 0 && this.pendingTokens.size === 0)) {
      return { sessionsUpdated: 0, tokensUpdated: 0 };
    }

    const sessionEntries = Array.from(this.pendingSessions.entries());
    const tokenEntries = Array.from(this.pendingTokens.entries());

    const result = this.runInTx(() => {
      let sessionsUpdated = 0;
      let tokensUpdated = 0;

      if (sessionEntries.length > 0) {
        const updateSessionStmt = this.db.prepare(
          "UPDATE user_sessions SET last_seen_at = ? WHERE session_id = ?",
        );
        for (const [sessionId, seenAtIso] of sessionEntries) {
          const res = updateSessionStmt.run(seenAtIso, sessionId);
          sessionsUpdated += Number(res.changes ?? 0);
        }
      }

      if (tokenEntries.length > 0) {
        const updateTokenStmt = this.db.prepare(
          "UPDATE api_tokens SET last_used_at = ? WHERE token_id = ?",
        );
        for (const [tokenId, usedAtIso] of tokenEntries) {
          const res = updateTokenStmt.run(usedAtIso, tokenId);
          tokensUpdated += Number(res.changes ?? 0);
        }
      }

      return { sessionsUpdated, tokensUpdated };
    });

    for (const [sessionId, flushedAt] of sessionEntries) {
      if (this.pendingSessions.get(sessionId) === flushedAt) {
        this.pendingSessions.delete(sessionId);
      }
    }
    for (const [tokenId, flushedAt] of tokenEntries) {
      if (this.pendingTokens.get(tokenId) === flushedAt) {
        this.pendingTokens.delete(tokenId);
      }
    }

    return result;
  }

  close(): void {
    if (this.closed) return;
    if (this.timer !== null) {
      clearInterval(this.timer);
      this.timer = null;
    }
    try {
      this.flushNow();
    } catch {
      // Ignore flush error if database handle was already closed externally.
    }
    this.closed = true;
    this.pendingSessions.clear();
    this.pendingTokens.clear();
  }
}
