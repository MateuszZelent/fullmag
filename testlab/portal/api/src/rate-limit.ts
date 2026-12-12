import type { IncomingMessage } from "node:http";

export interface TokenBucketRateLimiterOptions {
  readonly burst: number;
  readonly refillPerSec: number;
  readonly maxTrackedKeys?: number;
  readonly nowMs?: () => number;
}

export interface RateLimitDecision {
  readonly allowed: boolean;
  readonly remainingTokens: number;
  readonly retryAfterSeconds: number;
}

export interface PortalRateLimitOptions {
  readonly remoteSyncBurst?: number;
  readonly remoteSyncRefillPerSec?: number;
  readonly authStartBurst?: number;
  readonly authStartRefillPerSec?: number;
  readonly campaignBurst?: number;
  readonly campaignRefillPerSec?: number;
  readonly maxSsePerPrincipal?: number;
}

interface BucketState {
  tokens: number;
  lastRefillMs: number;
}

export class TokenBucketRateLimiter {
  private readonly burst: number;
  private readonly refillPerSec: number;
  private readonly maxTrackedKeys: number;
  private readonly nowMs: () => number;
  private readonly buckets = new Map<string, BucketState>();

  constructor(options: TokenBucketRateLimiterOptions);
  constructor(burst: number, refillPerSec: number, maxTrackedKeys?: number);
  constructor(
    optionsOrBurst: TokenBucketRateLimiterOptions | number,
    refillPerSecArg?: number,
    maxTrackedKeysArg?: number,
  ) {
    if (typeof optionsOrBurst === "number") {
      this.burst = Math.max(1, optionsOrBurst);
      this.refillPerSec = Math.max(0, refillPerSecArg ?? 0);
      this.maxTrackedKeys = Math.max(64, maxTrackedKeysArg ?? 4096);
      this.nowMs = Date.now;
    } else {
      this.burst = Math.max(1, optionsOrBurst.burst);
      this.refillPerSec = Math.max(0, optionsOrBurst.refillPerSec);
      this.maxTrackedKeys = Math.max(64, optionsOrBurst.maxTrackedKeys ?? 4096);
      this.nowMs = optionsOrBurst.nowMs ?? Date.now;
    }
  }

  consume(key: string, cost = 1): RateLimitDecision {
    const normalizedKey = key.trim() || "anonymous";
    const required = Math.max(1, cost);
    const now = this.nowMs();

    let bucket = this.buckets.get(normalizedKey);
    if (!bucket) {
      if (this.buckets.size >= this.maxTrackedKeys) {
        this.evictOldestKey();
      }
      bucket = { tokens: this.burst, lastRefillMs: now };
      this.buckets.set(normalizedKey, bucket);
    } else {
      const elapsedSec = Math.max(0, (now - bucket.lastRefillMs) / 1000);
      if (elapsedSec > 0 && this.refillPerSec > 0) {
        bucket.tokens = Math.min(this.burst, bucket.tokens + elapsedSec * this.refillPerSec);
      }
      bucket.lastRefillMs = now;
      // Refresh insertion order for simple LRU eviction under key-flood.
      this.buckets.delete(normalizedKey);
      this.buckets.set(normalizedKey, bucket);
    }

    if (bucket.tokens >= required) {
      bucket.tokens -= required;
      return {
        allowed: true,
        remainingTokens: bucket.tokens,
        retryAfterSeconds: 0,
      };
    }

    const deficit = required - bucket.tokens;
    const retryAfterSeconds =
      this.refillPerSec > 0 ? Math.max(1, Math.ceil(deficit / this.refillPerSec)) : 60;
    return {
      allowed: false,
      remainingTokens: bucket.tokens,
      retryAfterSeconds,
    };
  }

  private evictOldestKey(): void {
    const oldest = this.buckets.keys().next();
    if (!oldest.done) {
      this.buckets.delete(oldest.value);
    }
  }
}

export class SseConnectionLimiter {
  private readonly maxPerPrincipal: number;
  private readonly activeByKey = new Map<string, number>();

  constructor(maxPerPrincipal = 16) {
    this.maxPerPrincipal = Math.max(1, Math.trunc(maxPerPrincipal));
  }

  tryAcquire(key: string): {
    readonly allowed: boolean;
    readonly activeCount: number;
    readonly release: () => void;
  } {
    const normalizedKey = key.trim() || "anonymous";
    const current = this.activeByKey.get(normalizedKey) ?? 0;
    if (current >= this.maxPerPrincipal) {
      return {
        allowed: false,
        activeCount: current,
        release: () => {},
      };
    }
    const next = current + 1;
    this.activeByKey.set(normalizedKey, next);
    let released = false;
    return {
      allowed: true,
      activeCount: next,
      release: () => {
        if (released) return;
        released = true;
        const active = this.activeByKey.get(normalizedKey) ?? 0;
        if (active <= 1) {
          this.activeByKey.delete(normalizedKey);
        } else {
          this.activeByKey.set(normalizedKey, active - 1);
        }
      },
    };
  }
}

export function extractClientIp(req: IncomingMessage, trustProxy: boolean): string {
  if (trustProxy) {
    const xff = req.headers["x-forwarded-for"];
    const rawXff = Array.isArray(xff) ? xff[0] : xff;
    if (typeof rawXff === "string" && rawXff.trim().length > 0) {
      const firstIp = rawXff.split(",")[0]?.trim();
      if (firstIp) return firstIp;
    }
  }
  return req.socket?.remoteAddress?.trim() || "unknown";
}
