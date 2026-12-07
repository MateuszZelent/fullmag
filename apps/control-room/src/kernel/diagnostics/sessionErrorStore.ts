"use client";

import { useSyncExternalStore } from "react";
import {
  normalizeControlRoomApiBase,
  resolveControlRoomApiBase,
} from "../api/apiRuntimeTarget";
import type {
  SessionErrorAppendRequest,
  SessionErrorEntry as ApiSessionErrorEntry,
  SessionErrorHistoryResource,
  SessionErrorOccurrence,
} from "../api/apiTypes";

export type SessionErrorCategory = "frontend" | "backend" | "api" | "model";
export type SessionErrorSeverity = "error" | "warning";
export type SessionErrorSyncStatus = "idle" | "loading" | "syncing" | "ready" | "offline";

export interface SessionErrorEntry {
  readonly id: string;
  readonly fingerprint: string;
  readonly category: SessionErrorCategory;
  readonly severity: SessionErrorSeverity;
  readonly source: string;
  readonly code: string | null;
  readonly title: string;
  readonly message: string;
  readonly detail: string | null;
  readonly path: string | null;
  readonly requestId: string | null;
  readonly firstSeenMs: number;
  readonly lastSeenMs: number;
  readonly count: number;
  readonly sessionId: string | null;
}

export interface SessionErrorInput {
  readonly category: SessionErrorCategory;
  readonly severity?: SessionErrorSeverity;
  readonly source: string;
  readonly code?: string | null;
  readonly title: string;
  readonly message: string;
  readonly detail?: string | null;
  readonly path?: string | null;
  readonly requestId?: string | null;
  readonly timestampMs?: number;
  readonly sessionId?: string | null;
}

export interface SessionErrorReportContext {
  readonly sessionId?: string | null;
  readonly sessionName?: string | null;
  readonly url?: string | null;
  readonly discretization?: string | null;
  readonly sceneRevision?: number | null;
  readonly meshRevision?: number | null;
  readonly runId?: string | null;
  readonly userAgent?: string | null;
  readonly viewport?: string | null;
  readonly generatedAtIso?: string;
}

export interface SessionErrorSnapshot {
  readonly sessionId: string | null;
  readonly scopeKey: string | null;
  readonly entries: readonly SessionErrorEntry[];
  readonly pendingCount: number;
  readonly pendingClear: boolean;
  readonly clearGeneration: number;
  readonly revision: number | null;
  readonly syncStatus: SessionErrorSyncStatus;
  readonly recoverableLegacyOutboxes: readonly RecoverableLegacyOutbox[];
}

export interface SessionErrorStorage {
  readonly length?: number;
  key?(index: number): string | null;
  keys?(): readonly string[];
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

export interface ParsedBackendScopeKey {
  readonly backend: string | null;
  readonly requestScope: string;
}

export type RecoverableLegacyOutboxFormat =
  | "legacy-session-only"
  | "legacy-backend-session"
  | "legacy-unverified-owner"
  | "legacy-v1-entries";

export interface RecoverableLegacyOutbox {
  readonly storageId: string;
  readonly storageKey: string;
  readonly sourceFormat: RecoverableLegacyOutboxFormat;
  readonly sessionId: string;
  readonly backend: string | null;
  readonly clearRequested: boolean;
  readonly clearGeneration: number | null;
  readonly pendingClearGeneration: number | null;
  readonly pendingCount: number;
  readonly occurrences: readonly SessionErrorOccurrence[];
}

export interface ApplyRecoverableLegacyOutboxOptions {
  readonly includeClear?: boolean;
}

interface StoreOptions {
  readonly storage?: SessionErrorStorage | null;
  readonly createEventId?: (timestampMs: number, sequence: number) => string;
  readonly localApiBaseUrl?: string | null;
}

interface PendingOccurrence {
  readonly clearGeneration: number | null;
  readonly afterClearRequest: boolean;
  readonly event: SessionErrorOccurrence;
}

interface Outbox {
  readonly version: 1;
  clearGeneration: number | null;
  pendingClearGeneration: number | null;
  clearRequested: boolean;
  occurrences: PendingOccurrence[];
}

interface ScopeState {
  readonly sessionId: string;
  readonly scopeKey: string;
  readonly storageId: string;
  outbox: Outbox;
  serverEntries: SessionErrorEntry[];
  revision: number | null;
  serverClearGeneration: number;
  syncStatus: SessionErrorSyncStatus;
}

type Listener = () => void;

const LEGACY_PREFIX = "fullmag:session-errors:v1:";
const OUTBOX_PREFIX = "fullmag:session-errors:outbox:v1:";
const GLOBAL_SCOPE = "__global__";
const MAX_ENTRIES = 150;
const MAX_OUTBOX_EVENTS = 200;
const MAX_FIELD_LEN = 2_400;
export const SESSION_ERROR_APPEND_BATCH_LIMIT = 20;

export function buildSessionErrorScopeKey(
  apiBaseUrl: string | null | undefined,
  requestScopeKey: string | null | undefined,
): string | null {
  const normalizedRequestScope = requestScopeKey?.trim();
  if (!normalizedRequestScope) return null;
  const backend = apiBaseUrl?.trim() || "local";
  return `${backend}::${normalizedRequestScope}`;
}

export function splitBackendScopeKey(scopeKey: string): ParsedBackendScopeKey {
  const trimmed = scopeKey.trim();
  const separatorIndex = trimmed.lastIndexOf("::");
  if (separatorIndex <= 0) {
    return { backend: null, requestScope: trimmed };
  }
  const candidateBackend = trimmed.slice(0, separatorIndex).trim();
  const candidateRequestScope = trimmed.slice(separatorIndex + 2).trim();
  const openBracket = candidateRequestScope.indexOf("[");
  const closeBracket = candidateRequestScope.indexOf("]");
  if (closeBracket >= 0 && (openBracket < 0 || closeBracket < openBracket)) {
    return { backend: null, requestScope: trimmed };
  }
  if (!candidateBackend || !candidateRequestScope) {
    return { backend: null, requestScope: trimmed };
  }
  return {
    backend: candidateBackend,
    requestScope: candidateRequestScope,
  };
}

interface ParsedRequestScopeIdentity {
  readonly sessionId: string;
  readonly sessionEpoch: string;
  readonly requestScopeEpoch: string;
}

function parseFullRequestScopeIdentity(
  requestScope: string,
): ParsedRequestScopeIdentity | null {
  if (!requestScope.includes("session=")) return null;
  const params = new URLSearchParams(requestScope);
  const sessionId = params.get("session")?.trim();
  const sessionEpoch = params.get("epoch")?.trim();
  const requestScopeEpoch = params.get("request_scope_epoch")?.trim();
  if (!sessionId || !sessionEpoch || !requestScopeEpoch) return null;
  return { sessionId, sessionEpoch, requestScopeEpoch };
}

function hasFullScopeIdentity(sessionId: string, scopeKey: string): boolean {
  const { backend, requestScope } = splitBackendScopeKey(scopeKey);
  if (!backend) return false;
  const identity = parseFullRequestScopeIdentity(requestScope);
  return identity !== null && identity.sessionId === sessionId;
}

function scopeKeyIncludesSessionId(scopeKey: string, sessionId: string): boolean {
  if (scopeKey === sessionId) return true;
  const { requestScope } = splitBackendScopeKey(scopeKey);
  if (!requestScope.includes("session=")) return false;
  return new URLSearchParams(requestScope).get("session") === sessionId;
}

function outboxStorageIdentity(
  sessionId: string | null,
  scopeKey: string | null,
): string | null {
  const normalizedSession = sessionId?.trim() || null;
  if (!normalizedSession) return null;
  const trimmedScope = scopeKey?.trim() || null;
  if (!trimmedScope) return normalizedSession;
  const { backend, requestScope } = splitBackendScopeKey(trimmedScope);
  if (backend && scopeKeyIncludesSessionId(trimmedScope, normalizedSession)) {
    const normalizedBackend = normalizeControlRoomApiBase(backend) ?? backend;
    return `${normalizedBackend}::${requestScope}`;
  }
  return scopeKeyIncludesSessionId(trimmedScope, normalizedSession)
    ? trimmedScope
    : `${normalizedSession}::${trimmedScope}`;
}

function verifiedEquivalentOutboxStorageIdentities(
  sessionId: string,
  scopeKey: string,
  canonicalStorageId: string,
): string[] {
  const { backend, requestScope } = splitBackendScopeKey(scopeKey);
  if (!backend) return [];
  const identity = parseFullRequestScopeIdentity(requestScope);
  if (!identity || identity.sessionId !== sessionId) return [];
  const normalizedBackend = normalizeControlRoomApiBase(backend) ?? backend;
  const candidates = new Set<string>([
    `${backend}::${requestScope}`,
    `${normalizedBackend}::${requestScope}`,
    `${normalizedBackend}/::${requestScope}`,
    `${sessionId}::${backend}::${requestScope}`,
    `${sessionId}::${normalizedBackend}::${requestScope}`,
    `${sessionId}::${normalizedBackend}/::${requestScope}`,
  ]);
  candidates.delete(canonicalStorageId);
  return Array.from(candidates);
}

function legacyBackendOutboxStorageIdentities(
  sessionId: string,
  scopeKey: string,
): string[] {
  const { backend } = splitBackendScopeKey(scopeKey);
  if (!backend) return [];
  const normalizedBackend = normalizeControlRoomApiBase(backend) ?? backend;
  const identities = new Set<string>([
    `${backend}::${sessionId}`,
    `${normalizedBackend}::${sessionId}`,
  ]);
  if (!normalizedBackend.endsWith("/")) {
    identities.add(`${normalizedBackend}/::${sessionId}`);
  }
  return Array.from(identities);
}

function listStorageKeys(storage: SessionErrorStorage): string[] {
  try {
    if (typeof storage.length === "number" && typeof storage.key === "function") {
      const keys: string[] = [];
      for (let index = 0; index < storage.length; index += 1) {
        const key = storage.key(index);
        if (typeof key === "string") {
          keys.push(key);
        }
      }
      return keys;
    }
    if (typeof storage.keys === "function") {
      return Array.from(storage.keys()).filter(
        (key): key is string => typeof key === "string",
      );
    }
  } catch {
    return [];
  }
  return [];
}

function isTruncatedIpv6BackendPrefix(prefix: string): boolean {
  const openBracket = prefix.lastIndexOf("[");
  const closeBracket = prefix.lastIndexOf("]");
  return openBracket >= 0 && openBracket > closeBracket;
}

function parseTruncatedIpv6LegacyStorageId(
  storageId: string,
  sessionId: string,
): string | null {
  const suffix = `::${sessionId}`;
  if (!storageId.endsWith(suffix)) return null;
  const prefix = storageId.slice(0, storageId.length - suffix.length).trim();
  if (!prefix || !isTruncatedIpv6BackendPrefix(prefix)) return null;
  return prefix;
}

function backendCandidatesForTruncatedMatch(
  backend: string | null,
  localApiBaseUrl?: string | null,
): string[] {
  const seeds: string[] = [];
  if (backend && backend !== "local") {
    seeds.push(backend);
  } else {
    if (localApiBaseUrl) seeds.push(localApiBaseUrl);
    seeds.push(resolveControlRoomApiBase());
  }
  const candidates = new Set<string>();
  for (const seed of seeds) {
    const trimmed = seed.trim();
    if (!trimmed) continue;
    candidates.add(trimmed);
    const normalized = normalizeControlRoomApiBase(trimmed);
    if (normalized) {
      candidates.add(normalized);
      try {
        candidates.add(new URL(normalized).toString().replace(/\/+$/, ""));
      } catch {
        // Ignore non-URL backend tokens.
      }
    }
  }
  return Array.from(candidates);
}

function backendMatchesTruncatedIpv6Prefix(
  backend: string | null,
  prefix: string,
  localApiBaseUrl?: string | null,
): boolean {
  const targetPrefix = `${prefix.toLowerCase()}::`;
  for (const candidate of backendCandidatesForTruncatedMatch(backend, localApiBaseUrl)) {
    if (candidate.toLowerCase().startsWith(targetPrefix)) {
      return true;
    }
  }
  return false;
}

function truncatedIpv6LegacyOutboxStorageIdentities(
  sessionId: string,
  scopeKey: string,
  localApiBaseUrl?: string | null,
): string[] {
  const { backend } = splitBackendScopeKey(scopeKey);
  const identities = new Set<string>();
  for (const candidate of backendCandidatesForTruncatedMatch(backend, localApiBaseUrl)) {
    const separatorIndex = candidate.indexOf("::");
    if (separatorIndex <= 0) continue;
    const prefix = candidate.slice(0, separatorIndex).trim();
    if (!isTruncatedIpv6BackendPrefix(prefix)) continue;
    identities.add(`${prefix}::${sessionId}`);
  }
  return Array.from(identities);
}

function mergeOptionalGeneration(
  left: number | null,
  right: number | null,
): number | null {
  if (left !== null && right !== null) return Math.max(left, right);
  return left ?? right;
}

function isLegacyLocalScope(
  scopeKey: string,
  localApiBaseUrl?: string | null,
): boolean {
  const { backend } = splitBackendScopeKey(scopeKey);
  if (!backend || backend === "local") return true;
  const normalizedBackend = normalizeControlRoomApiBase(backend) ?? backend;
  if (localApiBaseUrl !== undefined && localApiBaseUrl !== null) {
    const normalizedLocal =
      normalizeControlRoomApiBase(localApiBaseUrl) ?? localApiBaseUrl.trim();
    return normalizedBackend === normalizedLocal;
  }
  const resolvedLocal = normalizeControlRoomApiBase(resolveControlRoomApiBase());
  if (resolvedLocal && normalizedBackend === resolvedLocal) {
    return true;
  }
  if (typeof window === "undefined") {
    try {
      const parsed = new URL(normalizedBackend);
      const isLoopback =
        parsed.hostname === "localhost" ||
        parsed.hostname === "127.0.0.1" ||
        parsed.hostname === "::1" ||
        parsed.hostname === "[::1]";
      const hasNoPathPrefix = parsed.pathname === "" || parsed.pathname === "/";
      return parsed.protocol === "http:" && isLoopback && hasNoPathPrefix;
    } catch {
      return false;
    }
  }
  return false;
}

function emptyOutbox(): Outbox {
  return { version: 1, clearGeneration: null, pendingClearGeneration: null, clearRequested: false, occurrences: [] };
}

function truncate(value: string | null | undefined, max = MAX_FIELD_LEN): string | null {
  const trimmed = value?.trim();
  if (!trimmed) return null;
  return trimmed.length > max ? `${trimmed.slice(0, max)}…` : trimmed;
}

function normalizeEventId(value: string): string {
  return value.replace(/[^A-Za-z0-9_:-]/g, "_").slice(0, 160) || `event-${Date.now()}`;
}

function safeTimestamp(value: number): number {
  return Number.isSafeInteger(value) && value >= 0 ? value : Date.now();
}

function normalizeOccurrence(event: SessionErrorOccurrence): SessionErrorOccurrence {
  const firstSeenMs = safeTimestamp(event.firstSeenMs);
  return {
    category: event.category,
    code: truncate(event.code, 80),
    count: Number.isSafeInteger(event.count) && event.count > 0 ? event.count : 1,
    detail: truncate(event.detail),
    eventId: normalizeEventId(event.eventId),
    firstSeenMs,
    lastSeenMs: Math.max(firstSeenMs, safeTimestamp(event.lastSeenMs)),
    message: truncate(event.message, 1_200) ?? "Application error",
    path: truncate(event.path, 300),
    requestId: truncate(event.requestId, 120),
    severity: event.severity,
    source: truncate(event.source, 120) ?? "unknown",
    title: truncate(event.title, 200) ?? "Application error",
  };
}

function fingerprint(input: Pick<SessionErrorEntry, "category" | "code" | "message" | "path" | "source" | "title">): string {
  return [
    input.category,
    input.source.trim().toLowerCase(),
    (input.code ?? "").trim().toLowerCase(),
    input.title.trim().toLowerCase(),
    (input.path ?? "").trim().toLowerCase(),
    input.message.trim().slice(0, 240).toLowerCase(),
  ].join("|");
}

export function buildSessionErrorFingerprint(input: {
  category: SessionErrorCategory;
  code?: string | null;
  message: string;
  path?: string | null;
  source: string;
  title: string;
}): string {
  return fingerprint({
    category: input.category,
    code: input.code ?? null,
    message: input.message,
    path: input.path ?? null,
    source: input.source,
    title: input.title,
  });
}

function storageKey(prefix: string, sessionId: string | null): string {
  return `${prefix}${sessionId?.trim() || GLOBAL_SCOPE}`;
}

function browserStorage(): SessionErrorStorage | null {
  if (typeof window === "undefined") return null;
  try {
    return window.sessionStorage;
  } catch {
    return null;
  }
}

function isCategory(value: unknown): value is SessionErrorCategory {
  return value === "frontend" || value === "backend" || value === "api" || value === "model";
}

function isSeverity(value: unknown): value is SessionErrorSeverity {
  return value === "error" || value === "warning";
}

function parseLegacyEntries(raw: string | null): SessionErrorEntry[] {
  if (!raw) return [];
  try {
    const value: unknown = JSON.parse(raw);
    if (!Array.isArray(value)) return [];
    return value.flatMap((item): SessionErrorEntry[] => {
      if (!item || typeof item !== "object") return [];
      const entry = item as Partial<SessionErrorEntry>;
      if (!isCategory(entry.category) || !isSeverity(entry.severity) ||
        typeof entry.id !== "string" || typeof entry.fingerprint !== "string" ||
        typeof entry.source !== "string" || typeof entry.title !== "string" ||
        typeof entry.message !== "string" || !Number.isSafeInteger(entry.lastSeenMs) ||
        (entry.lastSeenMs ?? -1) < 0 || !Number.isSafeInteger(entry.count) ||
        (entry.count ?? 0) < 1) return [];
      return [{
        category: entry.category,
        code: entry.code ?? null,
        count: entry.count!,
        detail: entry.detail ?? null,
        fingerprint: entry.fingerprint,
        firstSeenMs: Number.isSafeInteger(entry.firstSeenMs) && (entry.firstSeenMs ?? -1) >= 0
          ? entry.firstSeenMs!
          : entry.lastSeenMs!,
        id: entry.id,
        lastSeenMs: entry.lastSeenMs!,
        message: entry.message,
        path: entry.path ?? null,
        requestId: entry.requestId ?? null,
        sessionId: entry.sessionId ?? null,
        severity: entry.severity,
        source: entry.source,
        title: entry.title,
      }];
    }).slice(0, MAX_ENTRIES);
  } catch {
    return [];
  }
}

function parseOutbox(raw: string | null): Outbox {
  if (!raw) return emptyOutbox();
  try {
    const value: unknown = JSON.parse(raw);
    if (!value || typeof value !== "object") return emptyOutbox();
    const record = value as Partial<Outbox>;
    if (record.version !== 1 || !Array.isArray(record.occurrences)) return emptyOutbox();
    const clearGeneration = Number.isSafeInteger(record.clearGeneration) && (record.clearGeneration ?? -1) >= 0
      ? record.clearGeneration!
      : null;
    const pendingClearGeneration = Number.isSafeInteger(record.pendingClearGeneration) && (record.pendingClearGeneration ?? -1) >= 0
      ? record.pendingClearGeneration!
      : null;
    const occurrences = record.occurrences.flatMap((item): PendingOccurrence[] => {
      if (!item || typeof item !== "object") return [];
      const pending = item as Partial<PendingOccurrence>;
      const event = pending.event as Partial<SessionErrorOccurrence> | undefined;
      if (!event || !isCategory(event.category) || !isSeverity(event.severity) ||
        typeof event.eventId !== "string" || !/^[A-Za-z0-9_:-]{1,160}$/.test(event.eventId) ||
        typeof event.source !== "string" || typeof event.title !== "string" ||
        typeof event.message !== "string" || !Number.isSafeInteger(event.firstSeenMs) ||
        (event.firstSeenMs ?? -1) < 0 || !Number.isSafeInteger(event.lastSeenMs) ||
        (event.lastSeenMs ?? -1) < (event.firstSeenMs ?? 0) ||
        !Number.isSafeInteger(event.count) || (event.count ?? 0) < 1) return [];
      const generation = pending.clearGeneration;
      if (generation !== null && (!Number.isSafeInteger(generation) || (generation ?? -1) < 0)) return [];
      return [{
        clearGeneration: generation ?? null,
        afterClearRequest: pending.afterClearRequest === true,
        event: normalizeOccurrence(event as SessionErrorOccurrence),
      }];
    });
    return {
      version: 1,
      clearGeneration,
      pendingClearGeneration,
      clearRequested: record.clearRequested === true || pendingClearGeneration !== null,
      occurrences: occurrences.slice(-MAX_OUTBOX_EVENTS),
    };
  } catch {
    return emptyOutbox();
  }
}

function readOutbox(storage: SessionErrorStorage | null, sessionId: string | null): Outbox {
  try {
    return storage ? parseOutbox(storage.getItem(storageKey(OUTBOX_PREFIX, sessionId))) : emptyOutbox();
  } catch {
    return emptyOutbox();
  }
}

function writeOutbox(storage: SessionErrorStorage | null, sessionId: string | null, outbox: Outbox): boolean {
  if (!storage) return false;
  const key = storageKey(OUTBOX_PREFIX, sessionId);
  try {
    if (outbox.occurrences.length === 0 && !outbox.clearRequested) {
      storage.removeItem(key);
    } else {
      storage.setItem(key, JSON.stringify(outbox));
    }
    return true;
  } catch {
    return false;
  }
}

function removeItem(storage: SessionErrorStorage | null, key: string): void {
  try { storage?.removeItem(key); } catch { /* Storage may be disabled. */ }
}

function occurrenceFromEntry(entry: SessionErrorEntry, eventId: string): SessionErrorOccurrence {
  return normalizeOccurrence({
    category: entry.category,
    code: entry.code,
    count: entry.count,
    detail: entry.detail,
    eventId,
    firstSeenMs: entry.firstSeenMs,
    lastSeenMs: entry.lastSeenMs,
    message: entry.message,
    path: entry.path,
    requestId: entry.requestId,
    severity: entry.severity,
    source: entry.source,
    title: entry.title,
  } as SessionErrorOccurrence);
}

function entryFromOccurrence(event: SessionErrorOccurrence, sessionId: string | null): SessionErrorEntry {
  return {
    category: event.category,
    code: event.code ?? null,
    count: event.count,
    detail: event.detail ?? null,
    fingerprint: buildSessionErrorFingerprint(event),
    firstSeenMs: event.firstSeenMs,
    id: `pending:${buildSessionErrorFingerprint(event)}`,
    lastSeenMs: event.lastSeenMs,
    message: event.message,
    path: event.path ?? null,
    requestId: event.requestId ?? null,
    sessionId,
    severity: event.severity,
    source: event.source,
    title: event.title,
  };
}

function serverEntry(entry: ApiSessionErrorEntry, sessionId: string): SessionErrorEntry {
  return {
    category: entry.category,
    code: entry.code ?? null,
    count: entry.count,
    detail: entry.detail ?? null,
    fingerprint: entry.fingerprint,
    firstSeenMs: entry.firstSeenMs,
    id: entry.id,
    lastSeenMs: entry.lastSeenMs,
    message: entry.message,
    path: entry.path ?? null,
    requestId: entry.requestId ?? null,
    sessionId: entry.sessionId ?? sessionId,
    severity: entry.severity,
    source: entry.source,
    title: entry.title,
  };
}

function visibleEntries(
  server: readonly SessionErrorEntry[],
  pending: readonly PendingOccurrence[],
  sessionId: string | null,
  clearGeneration: number,
): SessionErrorEntry[] {
  const entries = new Map(server.map((entry) => [entry.fingerprint, entry]));
  const pendingByFingerprint = new Map<string, SessionErrorEntry>();
  for (const item of pending) {
    if (item.clearGeneration !== null && item.clearGeneration < clearGeneration) continue;
    const entry = entryFromOccurrence(item.event, sessionId);
    const serverEntry = entries.get(entry.fingerprint);
    if (serverEntry && entry.lastSeenMs <= serverEntry.lastSeenMs) continue;
    const previous = pendingByFingerprint.get(entry.fingerprint);
    pendingByFingerprint.set(entry.fingerprint, previous ? {
      ...previous,
      count: previous.count + entry.count,
      detail: entry.detail ?? previous.detail,
      firstSeenMs: Math.min(previous.firstSeenMs, entry.firstSeenMs),
      lastSeenMs: Math.max(previous.lastSeenMs, entry.lastSeenMs),
      requestId: entry.requestId ?? previous.requestId,
      severity: previous.severity === "error" || entry.severity === "error" ? "error" : "warning",
    } : entry);
  }
  for (const [key, pendingEntry] of pendingByFingerprint) {
    const previous = entries.get(key);
    entries.set(key, previous ? {
      ...previous,
      count: previous.count + pendingEntry.count,
      detail: pendingEntry.detail ?? previous.detail,
      firstSeenMs: Math.min(previous.firstSeenMs, pendingEntry.firstSeenMs),
      lastSeenMs: Math.max(previous.lastSeenMs, pendingEntry.lastSeenMs),
      requestId: pendingEntry.requestId ?? previous.requestId,
      severity: previous.severity === "error" || pendingEntry.severity === "error" ? "error" : "warning",
    } : pendingEntry);
  }
  return Array.from(entries.values()).sort((a, b) => b.lastSeenMs - a.lastSeenMs).slice(0, MAX_ENTRIES);
}

class SessionErrorStore {
  private readonly hasExplicitStorage: boolean;
  private readonly explicitStorage: SessionErrorStorage | null;
  private readonly createEventId: (timestampMs: number, sequence: number) => string;
  private readonly localApiBaseUrl?: string | null;
  private sessionId: string | null = null;
  private scopeKey: string | null = null;
  private globalOutbox = emptyOutbox();
  private localDiskGlobalMigrated = false;
  private readonly scopeStates = new Map<string, ScopeState>();
  private sequence = 0;
  private snapshot: SessionErrorSnapshot = {
    sessionId: null,
    scopeKey: null,
    entries: [],
    pendingCount: 0,
    pendingClear: false,
    clearGeneration: 0,
    revision: null,
    syncStatus: "idle",
    recoverableLegacyOutboxes: [],
  };
  private readonly listeners = new Set<Listener>();
  private readonly outboxListeners = new Set<Listener>();

  constructor(options: StoreOptions) {
    this.hasExplicitStorage = options.storage !== undefined;
    this.explicitStorage = options.storage ?? null;
    this.localApiBaseUrl = options.localApiBaseUrl;
    this.createEventId = options.createEventId ?? ((time, sequence) => {
      const id = typeof crypto?.randomUUID === "function" ? crypto.randomUUID() : Math.random().toString(36).slice(2, 14);
      return `event-${time}-${sequence}-${id}`;
    });
  }

  private get storage(): SessionErrorStorage | null {
    return this.hasExplicitStorage ? this.explicitStorage : browserStorage();
  }

  subscribe = (listener: Listener): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  subscribeOutbox = (listener: Listener): (() => void) => {
    this.outboxListeners.add(listener);
    return () => this.outboxListeners.delete(listener);
  };

  getSnapshot = (): SessionErrorSnapshot => this.snapshot;

  getActiveScopeKey = (): string | null => this.scopeKey;

  clearSessionScopeIfActive(expectedScopeKey: string | null): void {
    const normalized = expectedScopeKey?.trim() || null;
    if (!normalized || this.scopeKey !== normalized) return;
    this.setSessionScope(null, null);
  }

  setSessionScope(sessionId: string | null, scopeKey: string | null): void {
    const nextId = sessionId?.trim() || null;
    const nextScope = nextId ? scopeKey?.trim() || null : null;
    if (this.sessionId === nextId && this.scopeKey === nextScope) return;
    const previousId = this.sessionId;
    const earlyOutbox = previousId === null ? this.globalOutbox : emptyOutbox();
    this.sessionId = nextId;
    this.scopeKey = nextScope;
    if (nextId && nextScope) {
      const allowLegacy = isLegacyLocalScope(nextScope, this.localApiBaseUrl);
      const fullIdentity = hasFullScopeIdentity(nextId, nextScope);
      let state = this.scopeStates.get(nextScope);
      if (!state) {
        const storageId = outboxStorageIdentity(nextId, nextScope) ?? nextId;
        state = {
          sessionId: nextId,
          scopeKey: nextScope,
          storageId,
          outbox: readOutbox(this.storage, storageId),
          serverEntries: [],
          revision: null,
          serverClearGeneration: 0,
          syncStatus: "loading",
        };
        this.scopeStates.set(nextScope, state);
        for (const equivalentStorageId of verifiedEquivalentOutboxStorageIdentities(
          nextId,
          nextScope,
          storageId,
        )) {
          this.migrateVerifiedOutbox(state, equivalentStorageId);
        }
        // Unverified legacy formats (missing full backend + session + epoch identity)
        // are NEVER auto-executed or auto-cleared against an epoch-qualified scope;
        // they stay preserved for explicit recovery via getRecoverableLegacyOutbox().
        if (allowLegacy && !fullIdentity) {
          this.migrateLegacy(state, nextId, true);
        }
      }
      const shouldClaimDiskGlobal = allowLegacy && !this.localDiskGlobalMigrated;
      if (allowLegacy && !fullIdentity) {
        this.migrateLegacy(state, null, previousId === null || shouldClaimDiskGlobal);
      }
      if (previousId === null || shouldClaimDiskGlobal) {
        this.mergeEarlyOutbox(
          state,
          previousId === null ? earlyOutbox : emptyOutbox(),
          shouldClaimDiskGlobal,
        );
        if (previousId === null) {
          this.globalOutbox = emptyOutbox();
        }
        if (shouldClaimDiskGlobal) {
          this.localDiskGlobalMigrated = true;
        }
      }
    }
    this.publish(true);
  }

  recordForScope(scopeKey: string | null, input: SessionErrorInput): void {
    if (scopeKey === this.scopeKey) this.record(input);
  }

  record(input: SessionErrorInput): SessionErrorEntry {
    const timestampMs = safeTimestamp(input.timestampMs ?? Date.now());
    const event = normalizeOccurrence({
      category: input.category,
      code: input.code ?? null,
      count: 1,
      detail: input.detail ?? null,
      eventId: this.createEventId(timestampMs, this.sequence++),
      firstSeenMs: timestampMs,
      lastSeenMs: timestampMs,
      message: input.message,
      path: input.path ?? null,
      requestId: input.requestId ?? null,
      severity: input.severity ?? "error",
      source: input.source,
      title: input.title,
    } as SessionErrorOccurrence);
    const state = this.activeState();
    const targetOutbox = state ? state.outbox : this.globalOutbox;
    const duplicateId = targetOutbox.occurrences.some((item) => item.event.eventId === event.eventId);
    const uniqueEvent = duplicateId
      ? normalizeOccurrence({ ...event, eventId: `${event.eventId}-${this.sequence++}` } as SessionErrorOccurrence)
      : event;
    targetOutbox.occurrences = [...targetOutbox.occurrences, {
      clearGeneration: targetOutbox.clearRequested
        ? targetOutbox.pendingClearGeneration
        : targetOutbox.clearGeneration,
      afterClearRequest: targetOutbox.clearRequested,
      event: uniqueEvent,
    }].slice(-MAX_OUTBOX_EVENTS);
    this.persistOutbox(state);
    this.publish(true);
    return entryFromOccurrence(uniqueEvent, this.sessionId);
  }

  clear(scopeKey?: string): void {
    if (scopeKey !== undefined) {
      const scoped = this.stateForScope(scopeKey);
      if (!scoped) return;
      this.clearScopeState(scoped);
      this.persistOutbox(scoped);
      this.publish(true);
      return;
    }
    const state = this.activeState();
    if (!state) {
      this.globalOutbox = {
        ...this.globalOutbox,
        occurrences: [],
        pendingClearGeneration: null,
        clearRequested: false,
      };
      this.persistOutbox(null);
      this.publish(true);
      return;
    }
    this.clearScopeState(state);
    this.persistOutbox(state);
    this.publish(true);
  }

  getAppendBatch(scopeKey?: string): SessionErrorAppendRequest | null {
    const targetScope = scopeKey ?? this.scopeKey;
    if (!targetScope) return null;
    const state = this.stateForScope(targetScope);
    if (!state) return null;
    const generation = state.outbox.clearGeneration;
    if (generation === null || state.outbox.clearRequested) return null;
    const events = state.outbox.occurrences
      .filter((item) => item.clearGeneration === generation)
      .slice(0, SESSION_ERROR_APPEND_BATCH_LIMIT)
      .map((item) => item.event);
    return events.length > 0 ? { clearGeneration: generation, events } : null;
  }

  hasPendingClear(scopeKey?: string): boolean {
    const targetScope = scopeKey ?? this.scopeKey;
    if (!targetScope) return false;
    const state = this.stateForScope(targetScope);
    return Boolean(state && state.outbox.clearRequested);
  }

  getRecoverableLegacyOutbox(scopeKey?: string): RecoverableLegacyOutbox[] {
    const storage = this.storage;
    if (!storage) return [];
    const targetScope = scopeKey?.trim() || this.scopeKey;
    if (!targetScope) return [];
    const state = this.scopeStates.get(targetScope) ?? null;
    const { backend, requestScope } = splitBackendScopeKey(targetScope);
    const parsedIdentity = parseFullRequestScopeIdentity(requestScope);
    const sessionId = state?.sessionId ?? parsedIdentity?.sessionId ?? null;
    if (!sessionId) return [];
    const activeStorageId = state?.storageId ?? outboxStorageIdentity(sessionId, targetScope);
    const normalizedBackend = backend ? (normalizeControlRoomApiBase(backend) ?? backend) : null;
    const results: RecoverableLegacyOutbox[] = [];
    const seenKeys = new Set<string>();

    const pushUnverifiedOwnerOutbox = (legacyStorageId: string): void => {
      if (legacyStorageId === activeStorageId) return;
      const key = storageKey(OUTBOX_PREFIX, legacyStorageId);
      if (seenKeys.has(key)) return;
      seenKeys.add(key);
      const outbox = readOutbox(storage, legacyStorageId);
      if (outbox.occurrences.length === 0 && !outbox.clearRequested) return;
      results.push({
        backend: null,
        clearGeneration: outbox.clearGeneration,
        clearRequested: outbox.clearRequested,
        occurrences: outbox.occurrences.map((item) => item.event),
        pendingClearGeneration: outbox.pendingClearGeneration,
        pendingCount: outbox.occurrences.length,
        sessionId,
        sourceFormat: "legacy-unverified-owner",
        storageId: legacyStorageId,
        storageKey: key,
      });
    };

    for (const legacyStorageId of legacyBackendOutboxStorageIdentities(sessionId, targetScope)) {
      if (legacyStorageId === activeStorageId) continue;
      const key = storageKey(OUTBOX_PREFIX, legacyStorageId);
      if (seenKeys.has(key)) continue;
      seenKeys.add(key);
      const outbox = readOutbox(storage, legacyStorageId);
      if (outbox.occurrences.length === 0 && !outbox.clearRequested) continue;
      results.push({
        backend: normalizedBackend,
        clearGeneration: outbox.clearGeneration,
        clearRequested: outbox.clearRequested,
        occurrences: outbox.occurrences.map((item) => item.event),
        pendingClearGeneration: outbox.pendingClearGeneration,
        pendingCount: outbox.occurrences.length,
        sessionId,
        sourceFormat: "legacy-backend-session",
        storageId: legacyStorageId,
        storageKey: key,
      });
    }

    // Historical b7fdc641b truncated IPv6 backend URLs at the first "::" inside
    // the IPv6 address (e.g. "http://[::1]:3197" -> "http://[::session-a"),
    // discarding host/port ownership at write time. Surface these unverified-owner
    // keys explicitly for matching IPv6 prefixes without ever auto-executing them.
    for (const truncatedStorageId of truncatedIpv6LegacyOutboxStorageIdentities(
      sessionId,
      targetScope,
      this.localApiBaseUrl,
    )) {
      pushUnverifiedOwnerOutbox(truncatedStorageId);
    }

    for (const storedKey of listStorageKeys(storage)) {
      if (!storedKey.startsWith(OUTBOX_PREFIX)) continue;
      if (seenKeys.has(storedKey)) continue;
      const storedId = storedKey.slice(OUTBOX_PREFIX.length);
      if (!storedId || storedId === activeStorageId) continue;
      const truncatedPrefix = parseTruncatedIpv6LegacyStorageId(storedId, sessionId);
      if (!truncatedPrefix) continue;
      if (!backendMatchesTruncatedIpv6Prefix(backend, truncatedPrefix, this.localApiBaseUrl)) {
        continue;
      }
      pushUnverifiedOwnerOutbox(storedId);
    }

    if (isLegacyLocalScope(targetScope, this.localApiBaseUrl)) {
      if (sessionId !== activeStorageId) {
        const masterKey = storageKey(OUTBOX_PREFIX, sessionId);
        if (!seenKeys.has(masterKey)) {
          seenKeys.add(masterKey);
          const outbox = readOutbox(storage, sessionId);
          if (outbox.occurrences.length > 0 || outbox.clearRequested) {
            results.push({
              backend: null,
              clearGeneration: outbox.clearGeneration,
              clearRequested: outbox.clearRequested,
              occurrences: outbox.occurrences.map((item) => item.event),
              pendingClearGeneration: outbox.pendingClearGeneration,
              pendingCount: outbox.occurrences.length,
              sessionId,
              sourceFormat: "legacy-session-only",
              storageId: sessionId,
              storageKey: masterKey,
            });
          }
        }
      }

      const v1Key = storageKey(LEGACY_PREFIX, sessionId);
      if (!seenKeys.has(v1Key)) {
        seenKeys.add(v1Key);
        const { matching } = this.readMatchingLegacyV1Entries(sessionId);
        if (matching.length > 0) {
          const seenEvents = new Set<string>();
          const occurrences: SessionErrorOccurrence[] = [];
          for (const entry of matching) {
            const eventId = normalizeEventId(`legacy-${entry.id}`);
            if (seenEvents.has(eventId)) continue;
            seenEvents.add(eventId);
            occurrences.push(occurrenceFromEntry(entry, eventId));
          }
          if (occurrences.length > 0) {
            results.push({
              backend: null,
              clearGeneration: null,
              clearRequested: false,
              occurrences,
              pendingClearGeneration: null,
              pendingCount: occurrences.length,
              sessionId,
              sourceFormat: "legacy-v1-entries",
              storageId: `legacy-v1:${sessionId}`,
              storageKey: v1Key,
            });
          }
        }
      }
    }

    return results;
  }

  applyRecoverableLegacyOutbox(
    scopeKey: string,
    legacyStorageId: string,
    options: ApplyRecoverableLegacyOutboxOptions = {},
  ): boolean {
    if (!this.storage) return false;
    const state = this.stateForScope(scopeKey);
    if (!state) return false;
    const candidate = this.getRecoverableLegacyOutbox(scopeKey).find(
      (item) => item.storageId === legacyStorageId || item.storageKey === legacyStorageId,
    );
    if (!candidate) return false;

    if (candidate.sourceFormat === "legacy-v1-entries") {
      const { matching, remaining } = this.readMatchingLegacyV1Entries(state.sessionId);
      if (matching.length === 0) return false;
      const known = new Set(state.outbox.occurrences.map((item) => item.event.eventId));
      const additions = matching.flatMap((entry): PendingOccurrence[] => {
        const eventId = normalizeEventId(`legacy-${entry.id}`);
        if (known.has(eventId)) return [];
        known.add(eventId);
        return [{
          clearGeneration: state.outbox.clearGeneration,
          afterClearRequest: false,
          event: occurrenceFromEntry(entry, eventId),
        }];
      });
      const nextOutbox: Outbox = additions.length > 0
        ? {
            ...state.outbox,
            occurrences: [...state.outbox.occurrences, ...additions].slice(-MAX_OUTBOX_EVENTS),
          }
        : state.outbox;
      if (!writeOutbox(this.storage, state.storageId, nextOutbox)) return false;
      state.outbox = nextOutbox;
      if (remaining.length === 0) {
        removeItem(this.storage, candidate.storageKey);
      } else {
        try {
          this.storage.setItem(candidate.storageKey, JSON.stringify(remaining));
        } catch {
          /* Storage may be disabled. */
        }
      }
      this.publish(true);
      return true;
    }

    const legacy = readOutbox(this.storage, candidate.storageId);
    if (legacy.occurrences.length === 0 && !legacy.clearRequested) return false;
    const includeClear = options.includeClear === true;
    if (!includeClear && legacy.occurrences.length === 0) {
      return false;
    }

    const prior = state.outbox;
    const known = new Set(prior.occurrences.map((item) => item.event.eventId));
    const additions: PendingOccurrence[] = [];
    for (const item of legacy.occurrences) {
      if (known.has(item.event.eventId)) continue;
      known.add(item.event.eventId);
      additions.push(
        includeClear
          ? item
          : {
              clearGeneration: prior.clearRequested
                ? prior.pendingClearGeneration
                : prior.clearGeneration,
              afterClearRequest: prior.clearRequested,
              event: item.event,
            },
      );
    }
    const clearRequested = prior.clearRequested || (includeClear && legacy.clearRequested);
    const clearGeneration = includeClear
      ? mergeOptionalGeneration(prior.clearGeneration, legacy.clearGeneration)
      : prior.clearGeneration;
    const pendingClearGeneration = clearRequested
      ? includeClear
        ? mergeOptionalGeneration(prior.pendingClearGeneration, legacy.pendingClearGeneration)
        : prior.pendingClearGeneration
      : null;
    const nextOutbox: Outbox = {
      version: 1,
      clearGeneration,
      pendingClearGeneration,
      clearRequested,
      occurrences: [...prior.occurrences, ...additions].slice(-MAX_OUTBOX_EVENTS),
    };
    if (!writeOutbox(this.storage, state.storageId, nextOutbox)) return false;
    state.outbox = nextOutbox;
    removeItem(this.storage, candidate.storageKey);
    this.publish(true);
    return true;
  }

  dismissRecoverableLegacyOutbox(legacyStorageId: string, scopeKey?: string): void {
    const storage = this.storage;
    const trimmed = legacyStorageId.trim();
    if (!storage || !trimmed) return;
    if (scopeKey !== undefined) {
      const candidate = this.getRecoverableLegacyOutbox(scopeKey).find(
        (item) => item.storageId === trimmed || item.storageKey === trimmed,
      );
      if (!candidate) return;
      if (candidate.sourceFormat === "legacy-v1-entries") {
        const { remaining } = this.readMatchingLegacyV1Entries(candidate.sessionId);
        if (remaining.length === 0) {
          removeItem(storage, candidate.storageKey);
        } else {
          try {
            storage.setItem(candidate.storageKey, JSON.stringify(remaining));
          } catch {
            /* Storage may be disabled. */
          }
        }
      } else {
        removeItem(storage, candidate.storageKey);
      }
      this.publish(true);
      return;
    }
    if (trimmed.startsWith("legacy-v1:")) {
      const targetSessionId = trimmed.slice("legacy-v1:".length);
      const key = storageKey(LEGACY_PREFIX, targetSessionId);
      const { remaining } = this.readMatchingLegacyV1Entries(targetSessionId);
      if (remaining.length === 0) {
        removeItem(storage, key);
      } else {
        try {
          storage.setItem(key, JSON.stringify(remaining));
        } catch {
          /* Storage may be disabled. */
        }
      }
      this.publish(true);
      return;
    }
    if (trimmed.startsWith(OUTBOX_PREFIX) || trimmed.startsWith(LEGACY_PREFIX)) {
      removeItem(storage, trimmed);
    } else {
      removeItem(storage, storageKey(OUTBOX_PREFIX, trimmed));
    }
    this.publish(true);
  }

  markSyncing(scopeKey: string): void {
    const state = this.stateForScope(scopeKey);
    if (!state) return;
    state.syncStatus = "syncing";
    this.publish();
  }

  markSyncReady(scopeKey: string): void {
    const state = this.stateForScope(scopeKey);
    if (!state) return;
    state.syncStatus = "ready";
    this.publish();
  }

  markSyncFailed(scopeKey: string): void {
    const state = this.stateForScope(scopeKey);
    if (!state) return;
    state.syncStatus = "offline";
    this.publish();
  }

  markGenerationUnknown(scopeKey: string): void {
    const state = this.stateForScope(scopeKey);
    if (!state) return;
    state.outbox = { ...state.outbox, clearGeneration: null };
    this.persistOutbox(state);
    this.publish();
  }

  applyResource(scopeKey: string, resource: SessionErrorHistoryResource): boolean {
    const state = this.stateForResource(scopeKey, resource);
    if (!state || (state.revision !== null && resource.revision < state.revision)) return false;
    state.revision = resource.revision;
    state.serverClearGeneration = resource.clearGeneration;
    state.serverEntries = resource.entries.map((entry) => serverEntry(entry, resource.sessionId));
    const original = state.outbox;
    let pendingGeneration = state.outbox.pendingClearGeneration;
    const firstClearRead = state.outbox.clearRequested && pendingGeneration === null;
    if (firstClearRead) pendingGeneration = resource.clearGeneration + 1;
    const clearConfirmed = state.outbox.clearRequested && !firstClearRead &&
      pendingGeneration !== null && resource.clearGeneration >= pendingGeneration;
    const occurrences = state.outbox.occurrences.flatMap((item): PendingOccurrence[] => {
      const afterRemoteClear = resource.clearedAtMs != null && item.event.firstSeenMs > resource.clearedAtMs;
      if (item.afterClearRequest) {
        if (clearConfirmed) {
          return resource.clearGeneration === pendingGeneration || afterRemoteClear
            ? [{ ...item, clearGeneration: resource.clearGeneration, afterClearRequest: false }]
            : [];
        }
        return item.clearGeneration === null || item.clearGeneration >= resource.clearGeneration ? [item] : [];
      }
      if (item.clearGeneration !== null && item.clearGeneration >= resource.clearGeneration) return [item];
      if (afterRemoteClear || (item.clearGeneration === null && resource.clearedAtMs == null)) {
        return [{ ...item, clearGeneration: resource.clearGeneration }];
      }
      return [];
    });
    const clearRequested = state.outbox.clearRequested && !clearConfirmed;
    state.outbox = {
      ...state.outbox,
      clearGeneration: resource.clearGeneration,
      pendingClearGeneration: clearRequested ? pendingGeneration ?? resource.clearGeneration + 1 : null,
      clearRequested,
      occurrences,
    };
    state.syncStatus = "ready";
    const outboxChanged = !sameOutbox(original, state.outbox);
    if (outboxChanged) this.persistOutbox(state);
    this.publish(outboxChanged);
    return true;
  }

  acknowledgeAppend(scopeKey: string, eventIds: readonly string[], resource: SessionErrorHistoryResource): boolean {
    const state = this.stateForResource(scopeKey, resource);
    if (!state) return false;
    const accepted = new Set(eventIds);
    state.outbox = {
      ...state.outbox,
      occurrences: state.outbox.occurrences.filter((item) => !accepted.has(item.event.eventId)),
    };
    this.persistOutbox(state);
    this.applyResource(scopeKey, resource);
    return true;
  }

  acknowledgeClear(scopeKey: string, resource: SessionErrorHistoryResource): boolean {
    const state = this.stateForResource(scopeKey, resource);
    if (!state) return false;
    const target = state.outbox.pendingClearGeneration;
    if (target !== null && resource.clearGeneration < target) return false;
    state.outbox = {
      ...state.outbox,
      clearGeneration: resource.clearGeneration,
      pendingClearGeneration: null,
      clearRequested: false,
      occurrences: state.outbox.occurrences.flatMap((item): PendingOccurrence[] => {
        if (item.afterClearRequest) {
          const afterRemoteClear = resource.clearedAtMs != null && item.event.firstSeenMs > resource.clearedAtMs;
          return target === null || resource.clearGeneration === target || afterRemoteClear
            ? [{ ...item, clearGeneration: resource.clearGeneration, afterClearRequest: false }]
            : [];
        }
        return item.clearGeneration === null || item.clearGeneration >= resource.clearGeneration ? [item] : [];
      }),
    };
    this.persistOutbox(state);
    return this.applyResource(scopeKey, resource) || resource.revision <= (state.revision ?? resource.revision);
  }

  resetForTests(): void {
    const storage = this.storage;
    if (storage) {
      for (const storedKey of listStorageKeys(storage)) {
        if (storedKey.startsWith(OUTBOX_PREFIX) || storedKey.startsWith(LEGACY_PREFIX)) {
          removeItem(storage, storedKey);
        }
      }
    }
    for (const state of this.scopeStates.values()) {
      removeItem(storage, storageKey(OUTBOX_PREFIX, state.storageId));
      for (const equivalentStorageId of verifiedEquivalentOutboxStorageIdentities(
        state.sessionId,
        state.scopeKey,
        state.storageId,
      )) {
        removeItem(storage, storageKey(OUTBOX_PREFIX, equivalentStorageId));
      }
      for (const legacyBackendStorageId of legacyBackendOutboxStorageIdentities(
        state.sessionId,
        state.scopeKey,
      )) {
        removeItem(storage, storageKey(OUTBOX_PREFIX, legacyBackendStorageId));
      }
      for (const truncatedStorageId of truncatedIpv6LegacyOutboxStorageIdentities(
        state.sessionId,
        state.scopeKey,
        this.localApiBaseUrl,
      )) {
        removeItem(storage, storageKey(OUTBOX_PREFIX, truncatedStorageId));
      }
      removeItem(storage, storageKey(OUTBOX_PREFIX, state.sessionId));
      removeItem(storage, storageKey(LEGACY_PREFIX, state.sessionId));
    }
    removeItem(storage, storageKey(OUTBOX_PREFIX, this.sessionId));
    removeItem(storage, storageKey(OUTBOX_PREFIX, null));
    removeItem(storage, storageKey(LEGACY_PREFIX, this.sessionId));
    removeItem(storage, storageKey(LEGACY_PREFIX, null));
    this.scopeStates.clear();
    this.sessionId = null;
    this.scopeKey = null;
    this.globalOutbox = emptyOutbox();
    this.localDiskGlobalMigrated = false;
    this.sequence = 0;
    this.publish(true);
  }

  private activeState(): ScopeState | null {
    return this.scopeKey ? (this.scopeStates.get(this.scopeKey) ?? null) : null;
  }

  private matchesScope(scopeKey: string): boolean {
    return this.sessionId !== null && this.scopeKey === scopeKey;
  }

  private stateForScope(scopeKey: string): ScopeState | null {
    if (!this.matchesScope(scopeKey)) return null;
    return this.scopeStates.get(scopeKey) ?? null;
  }

  private stateForResource(scopeKey: string, resource: SessionErrorHistoryResource): ScopeState | null {
    const state = this.stateForScope(scopeKey);
    if (!state || resource.sessionId !== state.sessionId) return null;
    return state;
  }

  private clearScopeState(state: ScopeState): void {
    const observed =
      state.outbox.clearGeneration ??
      (state.revision === null ? null : state.serverClearGeneration);
    state.outbox = {
      ...state.outbox,
      occurrences: [],
      pendingClearGeneration: state.outbox.clearRequested
        ? state.outbox.pendingClearGeneration
        : observed === null ? null : observed + 1,
      clearRequested: true,
    };
  }

  private readMatchingLegacyV1Entries(
    sessionId: string,
  ): { readonly matching: SessionErrorEntry[]; readonly remaining: SessionErrorEntry[] } {
    if (!this.storage) return { matching: [], remaining: [] };
    const legacyKey = storageKey(LEGACY_PREFIX, sessionId);
    let legacy: SessionErrorEntry[];
    try {
      legacy = parseLegacyEntries(this.storage.getItem(legacyKey));
    } catch {
      return { matching: [], remaining: [] };
    }
    const matching: SessionErrorEntry[] = [];
    const remaining: SessionErrorEntry[] = [];
    for (const entry of legacy) {
      if (entry.sessionId === null || entry.sessionId === sessionId) {
        matching.push(entry);
      } else {
        remaining.push(entry);
      }
    }
    return { matching, remaining };
  }

  private migrateVerifiedOutbox(state: ScopeState, equivalentStorageId: string): void {
    if (!this.storage || equivalentStorageId === state.storageId) return;
    const equivalentKey = storageKey(OUTBOX_PREFIX, equivalentStorageId);
    const equivalent = readOutbox(this.storage, equivalentStorageId);
    if (equivalent.occurrences.length === 0 && !equivalent.clearRequested) return;
    const prior = state.outbox;
    const known = new Set(prior.occurrences.map((item) => item.event.eventId));
    const additions = equivalent.occurrences.filter((item) => {
      if (known.has(item.event.eventId)) return false;
      known.add(item.event.eventId);
      return true;
    });
    const clearRequested = prior.clearRequested || equivalent.clearRequested;
    const clearGeneration = mergeOptionalGeneration(
      prior.clearGeneration,
      equivalent.clearGeneration,
    );
    const pendingClearGeneration = clearRequested
      ? mergeOptionalGeneration(
          prior.pendingClearGeneration,
          equivalent.pendingClearGeneration,
        )
      : null;
    state.outbox = {
      version: 1,
      clearGeneration,
      pendingClearGeneration,
      clearRequested,
      occurrences: [...prior.occurrences, ...additions].slice(-MAX_OUTBOX_EVENTS),
    };
    if (writeOutbox(this.storage, state.storageId, state.outbox)) {
      removeItem(this.storage, equivalentKey);
    }
  }

  private migrateLegacy(
    state: ScopeState,
    readSessionId: string | null,
    includeUnowned: boolean,
  ): void {
    if (!this.storage) return;
    const legacyKey = storageKey(LEGACY_PREFIX, readSessionId);
    let legacy: SessionErrorEntry[];
    try {
      legacy = parseLegacyEntries(this.storage.getItem(legacyKey));
    } catch {
      return;
    }
    if (legacy.length === 0) return;
    const matching: SessionErrorEntry[] = [];
    const remaining: SessionErrorEntry[] = [];
    for (const entry of legacy) {
      const ownerMatches =
        entry.sessionId === null
          ? includeUnowned
          : entry.sessionId === state.sessionId;
      if (ownerMatches) {
        matching.push(entry);
      } else {
        remaining.push(entry);
      }
    }
    if (matching.length === 0) return;
    const known = new Set(state.outbox.occurrences.map((item) => item.event.eventId));
    const additions = matching.flatMap((entry): PendingOccurrence[] => {
      const eventId = normalizeEventId(`legacy-${entry.id}`);
      if (known.has(eventId)) return [];
      known.add(eventId);
      return [{
        clearGeneration: state.outbox.clearGeneration,
        afterClearRequest: false,
        event: occurrenceFromEntry(entry, eventId),
      }];
    });
    if (additions.length > 0) {
      const prior = state.outbox;
      state.outbox = {
        ...prior,
        occurrences: [...prior.occurrences, ...additions].slice(-MAX_OUTBOX_EVENTS),
      };
    }
    if (writeOutbox(this.storage, state.storageId, state.outbox)) {
      if (remaining.length === 0) {
        removeItem(this.storage, legacyKey);
      } else {
        try {
          this.storage.setItem(legacyKey, JSON.stringify(remaining));
        } catch {
          /* Storage may be disabled. */
        }
      }
    }
  }

  private mergeEarlyOutbox(
    state: ScopeState,
    memoryOutbox: Outbox,
    allowDiskGlobal: boolean,
  ): void {
    const diskOutbox = allowDiskGlobal ? readOutbox(this.storage, null) : emptyOutbox();
    const known = new Set(state.outbox.occurrences.map((item) => item.event.eventId));
    const early: PendingOccurrence[] = [];
    for (const item of [...memoryOutbox.occurrences, ...diskOutbox.occurrences]) {
      if (known.has(item.event.eventId)) continue;
      known.add(item.event.eventId);
      early.push({
        ...item,
        clearGeneration: state.outbox.clearGeneration,
        afterClearRequest: false,
      });
    }
    if (early.length === 0) return;
    state.outbox = { ...state.outbox, occurrences: [...state.outbox.occurrences, ...early].slice(-MAX_OUTBOX_EVENTS) };
    if (writeOutbox(this.storage, state.storageId, state.outbox)) {
      if (allowDiskGlobal || memoryOutbox.occurrences.length > 0) {
        removeItem(this.storage, storageKey(OUTBOX_PREFIX, null));
      }
    }
  }

  private persistOutbox(state: ScopeState | null): void {
    writeOutbox(
      this.storage,
      state ? state.storageId : null,
      state ? state.outbox : this.globalOutbox,
    );
  }

  private publish(outboxChanged = false): void {
    const state = this.activeState();
    const outbox = state ? state.outbox : this.globalOutbox;
    const serverEntries = state ? state.serverEntries : [];
    const serverClearGeneration = state ? state.serverClearGeneration : 0;
    const revision = state ? state.revision : null;
    const syncStatus: SessionErrorSyncStatus = state ? state.syncStatus : "idle";
    const pendingClear = outbox.clearRequested;
    const hideServer = pendingClear && (outbox.pendingClearGeneration === null ||
      outbox.pendingClearGeneration > serverClearGeneration);
    const entries = visibleEntries(
      hideServer ? [] : serverEntries,
      outbox.occurrences,
      this.sessionId,
      serverClearGeneration,
    );
    const recoverableLegacyOutboxes = this.scopeKey
      ? this.getRecoverableLegacyOutbox(this.scopeKey)
      : [];
    this.snapshot = {
      sessionId: this.sessionId,
      scopeKey: this.scopeKey,
      entries: Object.freeze(entries),
      pendingCount: outbox.occurrences.filter((item) => item.clearGeneration === null ||
        item.clearGeneration >= serverClearGeneration).length,
      pendingClear,
      clearGeneration: outbox.pendingClearGeneration ?? outbox.clearGeneration ?? serverClearGeneration,
      revision,
      syncStatus,
      recoverableLegacyOutboxes: Object.freeze(recoverableLegacyOutboxes),
    };
    for (const listener of this.listeners) listener();
    if (outboxChanged) for (const listener of this.outboxListeners) listener();
  }
}

function sameOutbox(left: Outbox, right: Outbox): boolean {
  return left.clearGeneration === right.clearGeneration &&
    left.pendingClearGeneration === right.pendingClearGeneration &&
    left.clearRequested === right.clearRequested &&
    left.occurrences.length === right.occurrences.length &&
    left.occurrences.every((item, index) => item.event.eventId === right.occurrences[index]?.event.eventId &&
      item.clearGeneration === right.occurrences[index]?.clearGeneration &&
      item.afterClearRequest === right.occurrences[index]?.afterClearRequest);
}

export function createSessionErrorStore(options: StoreOptions = {}): SessionErrorStore {
  return new SessionErrorStore(options);
}

export const sessionErrorStore = createSessionErrorStore();

export function mergeErrorLists(primary: readonly SessionErrorEntry[], secondary: readonly SessionErrorEntry[]): SessionErrorEntry[] {
  const entries = new Map<string, SessionErrorEntry>();
  for (const entry of [...primary, ...secondary]) {
    const existing = entries.get(entry.fingerprint);
    entries.set(entry.fingerprint, existing ? {
      ...existing,
      count: Math.max(existing.count, entry.count),
      detail: existing.detail ?? entry.detail,
      firstSeenMs: Math.min(existing.firstSeenMs, entry.firstSeenMs),
      lastSeenMs: Math.max(existing.lastSeenMs, entry.lastSeenMs),
      requestId: existing.requestId ?? entry.requestId,
      severity: existing.severity === "error" || entry.severity === "error" ? "error" : "warning",
    } : entry);
  }
  return Array.from(entries.values()).sort((a, b) => b.lastSeenMs - a.lastSeenMs).slice(0, MAX_ENTRIES);
}

export interface LiveProblemSummaryLike {
  readonly id: string;
  readonly source: string;
  readonly code: string;
  readonly message: string;
  readonly detail?: string;
  readonly revision?: string;
  readonly severity: "error" | "warning" | "info";
}

export function liveProblemsToSessionErrorEntries(
  rows: readonly LiveProblemSummaryLike[],
  sessionId: string | null,
): SessionErrorEntry[] {
  return rows
    .filter((row) => row.severity === "error" || row.severity === "warning")
    .map((row) => {
      const category: SessionErrorCategory =
        row.source.toLowerCase().includes("geometry") ||
        row.source.toLowerCase().includes("model")
          ? "model"
          : "backend";
      const title = `${row.source}: ${row.code || row.severity}`;
      const message = row.message || row.detail || "Backend diagnostic reported.";
      const detail =
        row.detail && row.detail !== row.message
          ? `${row.detail}${row.revision ? ` (rev ${row.revision})` : ""}`
          : row.revision
            ? `Revision: ${row.revision}`
            : null;
      return {
        category,
        code: row.code || null,
        count: 1,
        detail,
        fingerprint: buildSessionErrorFingerprint({
          category,
          code: row.code || null,
          message,
          path: row.id,
          source: `backend:${row.source}`,
          title,
        }),
        firstSeenMs: 0,
        id: `problem:${row.id}`,
        lastSeenMs: 0,
        message,
        path: row.id,
        requestId: null,
        sessionId,
        severity: row.severity === "warning" ? "warning" : "error",
        source: `backend:${row.source}`,
        title,
      };
    });
}

export function countScopedSessionErrors(
  snapshot: SessionErrorSnapshot,
  activeSessionId?: string | null,
  liveProblems: readonly LiveProblemSummaryLike[] = [],
): number {
  const matchesSession =
    activeSessionId === undefined || snapshot.sessionId === activeSessionId;
  const recordedEntries = matchesSession ? snapshot.entries : [];
  const liveEntries =
    liveProblems.length > 0
      ? liveProblemsToSessionErrorEntries(
          liveProblems,
          activeSessionId ?? snapshot.sessionId,
        )
      : [];
  const merged =
    liveEntries.length > 0
      ? mergeErrorLists(recordedEntries, liveEntries)
      : recordedEntries;
  return merged.filter((entry) => entry.severity === "error").length;
}

export function useSessionErrors(): SessionErrorSnapshot {
  return useSyncExternalStore(sessionErrorStore.subscribe, sessionErrorStore.getSnapshot, sessionErrorStore.getSnapshot);
}

export function useSessionErrorCount(
  activeSessionId?: string | null,
  liveProblems: readonly LiveProblemSummaryLike[] = [],
): number {
  const snapshot = useSessionErrors();
  return countScopedSessionErrors(snapshot, activeSessionId, liveProblems);
}

const CATEGORY_LABELS: Record<SessionErrorCategory, string> = {
  api: "API / WS", backend: "Backend", frontend: "Frontend", model: "Model",
};

export function sessionErrorCategoryLabel(category: SessionErrorCategory): string {
  return CATEGORY_LABELS[category];
}

export function formatSingleSessionErrorForAi(entry: SessionErrorEntry, context: SessionErrorReportContext = {}): string {
  const seen = entry.lastSeenMs > 0
    ? `\`${new Date(entry.lastSeenMs).toISOString()}\`${entry.count > 1 && entry.firstSeenMs > 0 ? ` (first seen \`${new Date(entry.firstSeenMs).toISOString()}\`)` : ""}`
    : "`active backend diagnostic`";
  const lines = [
    `### [${entry.category.toUpperCase()} · ${entry.severity.toUpperCase()}] ${entry.title}${entry.code ? ` (\`${entry.code}\`)` : ""}${entry.count > 1 ? ` ×${entry.count}` : ""}`,
    `- **Last seen:** ${seen}`,
    `- **Source:** \`${entry.source}\``,
  ];
  if (entry.path) lines.push(`- **Target / Path:** \`${entry.path}\``);
  if (entry.requestId) lines.push(`- **Request ID:** \`${entry.requestId}\``);
  if (context.sessionId) lines.push(`- **Session:** \`${context.sessionId}\``);
  lines.push(`- **Message:** ${entry.message}`);
  if (entry.detail) lines.push("", "```text", entry.detail, "```");
  return lines.join("\n");
}

export function formatSessionErrorsForAiReport(entries: readonly SessionErrorEntry[], context: SessionErrorReportContext = {}): string {
  const counts: Record<SessionErrorCategory, number> = { api: 0, backend: 0, frontend: 0, model: 0 };
  for (const entry of entries) counts[entry.category] += 1;
  const lines = [
    "# Fullmag Session Error Report",
    "",
    "Paste this diagnostic report into an AI assistant or issue tracker to reproduce and debug the errors recorded during this Fullmag Control Room session.",
    "",
    "## Session Context",
    `- **Generated (UTC):** \`${context.generatedAtIso ?? new Date().toISOString()}\``,
    `- **Session ID:** \`${context.sessionId ?? "none"}\``,
  ];
  if (context.sessionName) lines.push(`- **Session name:** ${context.sessionName}`);
  if (context.url) lines.push(`- **URL:** ${context.url}`);
  if (context.discretization) lines.push(`- **Solver lane:** \`${context.discretization.toUpperCase()}\``);
  if (context.sceneRevision != null || context.meshRevision != null) {
    lines.push(`- **Revisions:** scene \`${context.sceneRevision ?? "unknown"}\` · mesh \`${context.meshRevision ?? "unknown"}\``);
  }
  if (context.runId) lines.push(`- **Active run:** \`${context.runId}\``);
  if (context.viewport) lines.push(`- **Viewport:** \`${context.viewport}\``);
  if (context.userAgent) lines.push(`- **Browser:** \`${context.userAgent}\``);
  lines.push(
    "", "## Summary",
    `- **Unique issues:** ${entries.length} (${entries.reduce((sum, entry) => sum + entry.count, 0)} total occurrences)`,
    `- **By source:** Frontend ${counts.frontend} · Backend ${counts.backend} · API/WS ${counts.api} · Model ${counts.model}`,
    "",
  );
  if (entries.length === 0) {
    lines.push("_No errors or warnings were recorded in this session._");
    return lines.join("\n");
  }
  lines.push("## Recorded Issues (newest first)", "");
  entries.forEach((entry, index) => lines.push(
    formatSingleSessionErrorForAi(entry).replace(/^### /, `### ${index + 1}. `), "",
  ));
  return lines.join("\n").trimEnd() + "\n";
}
