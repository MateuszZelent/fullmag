"use client";

import { useEffect, useState } from "react";

import type { BinaryDownloadOptions, RequestOptions } from "./apiTypes";

export type AuthenticatedQueryParams = Record<
  string,
  string | number | boolean | null | undefined
>;

export interface AuthenticatedBinaryFetchOptions extends RequestOptions {
  readonly pathParams?: Record<string, string>;
  readonly query?: AuthenticatedQueryParams;
}

export interface AuthenticatedBinaryFetchClient {
  readonly resourceCacheScope: string;
  fetchAuthenticatedResponse(
    path: string,
    options?: AuthenticatedBinaryFetchOptions,
  ): Promise<Response>;
}

export interface AuthenticatedBlobResult {
  readonly blob: Blob;
  readonly contentType: string | null;
  readonly fileName: string | null;
}

export interface BinaryDownloadResult {
  readonly byteLength: number;
  readonly contentType: string | null;
  readonly fileName: string;
}

export interface AuthenticatedBlobUrlState {
  readonly error: Error | null;
  readonly loading: boolean;
  readonly url: string | null;
}

const DEFAULT_DOWNLOAD_FILE_NAME = "download.bin";

/**
 * Extracts a safe download filename from a `Content-Disposition` response header.
 * Supports RFC 5987 (`filename*=UTF-8''...`) and quoted/unquoted `filename=...`.
 */
export function parseContentDispositionFileName(
  headerValue: string | null | undefined,
): string | null {
  if (!headerValue) return null;

  const utf8Match = /filename\*\s*=\s*(?:UTF-8|utf-8)''([^;]+)/i.exec(headerValue);
  if (utf8Match?.[1]) {
    try {
      const decoded = sanitizeDownloadFileName(decodeURIComponent(utf8Match[1].trim()));
      if (decoded) return decoded;
    } catch {
      // Fall through to plain filename parsing.
    }
  }

  const quotedMatch = /filename\s*=\s*"((?:\\.|[^"\\])*)"/i.exec(headerValue);
  if (quotedMatch?.[1]) {
    const unescaped = quotedMatch[1].replace(/\\(.)/g, "$1");
    const sanitized = sanitizeDownloadFileName(unescaped);
    if (sanitized) return sanitized;
  }

  const bareMatch = /filename\s*=\s*([^;\s]+)/i.exec(headerValue);
  if (bareMatch?.[1]) {
    const sanitized = sanitizeDownloadFileName(bareMatch[1]);
    if (sanitized) return sanitized;
  }

  return null;
}

function sanitizeDownloadFileName(raw: string): string | null {
  const base = raw
    .replace(/[\u0000-\u001f\u007f]/g, "")
    .trim()
    .split(/[\\/]/)
    .pop()
    ?.trim();
  if (!base || base === "." || base === "..") return null;
  return base;
}

function fallbackFileNameFromPath(path: string, fallback?: string): string {
  const fromFallback = fallback ? sanitizeDownloadFileName(fallback) : null;
  if (fromFallback) return fromFallback;
  const withoutQuery = path.split("?", 1)[0] ?? "";
  const segment = withoutQuery.split("/").pop();
  if (segment) {
    try {
      const sanitized = sanitizeDownloadFileName(decodeURIComponent(segment));
      if (sanitized && sanitized !== "download" && sanitized !== "archive" && sanitized !== "content") {
        return sanitized;
      }
    } catch {
      // Ignore malformed URI components.
    }
  }
  return DEFAULT_DOWNLOAD_FILE_NAME;
}

/**
 * Performs an authenticated binary GET using `ControlRoomApi`'s transport
 * (inheriting Bearer token / local bridge capability / credentials / session
 * headers) and returns the response `Blob` alongside content metadata.
 */
export async function fetchAuthenticatedBlob(
  client: AuthenticatedBinaryFetchClient,
  path: string,
  options?: AuthenticatedBinaryFetchOptions,
): Promise<AuthenticatedBlobResult> {
  const response = await client.fetchAuthenticatedResponse(path, options);
  const blob = await response.blob();
  return {
    blob,
    contentType: response.headers.get("content-type"),
    fileName: parseContentDispositionFileName(
      response.headers.get("content-disposition"),
    ),
  };
}

/**
 * Downloads an authenticated binary endpoint to the user's device via a
 * temporary `Blob` URL, avoiding unauthenticated `<a href>` navigations and
 * never placing auth tokens in URL query strings.
 */
export async function downloadBinaryToDevice(
  client: AuthenticatedBinaryFetchClient,
  path: string,
  options?: BinaryDownloadOptions & {
    readonly pathParams?: Record<string, string>;
    readonly query?: AuthenticatedQueryParams;
  },
): Promise<BinaryDownloadResult> {
  if (typeof document === "undefined" || typeof URL === "undefined") {
    throw new Error("Binary downloads are unavailable in this environment.");
  }

  const { blob, contentType, fileName } = await fetchAuthenticatedBlob(
    client,
    path,
    options,
  );
  const resolvedName =
    fileName ?? fallbackFileNameFromPath(path, options?.fallbackFileName);

  const objectUrl = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.download = resolvedName;
  anchor.href = objectUrl;
  anchor.rel = "noopener";
  anchor.style.display = "none";
  document.body?.appendChild(anchor);
  anchor.click();
  globalThis.setTimeout(() => {
    anchor.parentNode?.removeChild(anchor);
    URL.revokeObjectURL(objectUrl);
  }, 0);

  return {
    byteLength: blob.size,
    contentType,
    fileName: resolvedName,
  };
}

interface RefCountedBlobEntry {
  readonly abortController: AbortController;
  readonly promise: Promise<string>;
  refCount: number;
  url: string | null;
}

const activeBlobEntries = new Map<string, RefCountedBlobEntry>();

function serializeBlobCacheKey(
  scope: string,
  path: string,
  query?: AuthenticatedQueryParams,
): string {
  if (!query) return `${scope}::${path}`;
  const entries = Object.entries(query)
    .filter(([, value]) => value !== undefined && value !== null)
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([key, value]) => `${encodeURIComponent(key)}=${encodeURIComponent(String(value))}`);
  return entries.length > 0
    ? `${scope}::${path}?${entries.join("&")}`
    : `${scope}::${path}`;
}

function acquireAuthenticatedBlobUrl(
  client: AuthenticatedBinaryFetchClient,
  path: string,
  options?: Omit<AuthenticatedBinaryFetchOptions, "signal">,
): { readonly promise: Promise<string>; readonly release: () => void } {
  const key = serializeBlobCacheKey(client.resourceCacheScope, path, options?.query);
  let entry = activeBlobEntries.get(key);
  if (!entry) {
    const abortController = new AbortController();
    const created: RefCountedBlobEntry = {
      abortController,
      promise: fetchAuthenticatedBlob(client, path, {
        ...options,
        signal: abortController.signal,
      }).then((result) => {
        if (created.refCount <= 0 || abortController.signal.aborted) {
          throw new DOMException("Aborted", "AbortError");
        }
        const objectUrl = URL.createObjectURL(result.blob);
        created.url = objectUrl;
        return objectUrl;
      }),
      refCount: 0,
      url: null,
    };
    activeBlobEntries.set(key, created);
    entry = created;
  }

  entry.refCount += 1;
  const boundEntry = entry;
  let released = false;

  return {
    promise: boundEntry.promise,
    release: () => {
      if (released) return;
      released = true;
      boundEntry.refCount -= 1;
      if (boundEntry.refCount <= 0) {
        if (activeBlobEntries.get(key) === boundEntry) {
          activeBlobEntries.delete(key);
        }
        boundEntry.abortController.abort();
        if (boundEntry.url) {
          URL.revokeObjectURL(boundEntry.url);
          boundEntry.url = null;
        }
      }
    },
  };
}

/**
 * Loads an authenticated binary image/media endpoint as a ref-counted `blob:`
 * URL for `<img src>` or download previews, revoking the URL automatically
 * once the last consumer unmounts or changes target.
 */
export function useAuthenticatedBlobUrl(
  client: AuthenticatedBinaryFetchClient | null | undefined,
  path: string | null | undefined,
  options?: Omit<AuthenticatedBinaryFetchOptions, "signal">,
): AuthenticatedBlobUrlState {
  const queryKey =
    client && path
      ? serializeBlobCacheKey(client.resourceCacheScope, path, options?.query)
      : null;

  const [resolved, setResolved] = useState<{
    readonly error: Error | null;
    readonly key: string;
    readonly url: string | null;
  } | null>(null);

  useEffect(() => {
    if (!client || !path || !queryKey) {
      return;
    }

    let cancelled = false;
    const handle = acquireAuthenticatedBlobUrl(client, path, options);
    void handle.promise.then(
      (url) => {
        if (cancelled) return;
        setResolved({ error: null, key: queryKey, url });
      },
      (error: unknown) => {
        if (cancelled) return;
        if (
          (error instanceof DOMException && error.name === "AbortError") ||
          (error instanceof Error && error.name === "AbortError")
        ) {
          return;
        }
        setResolved({
          error:
            error instanceof Error
              ? error
              : new Error("Failed to load authenticated resource."),
          key: queryKey,
          url: null,
        });
      },
    );

    return () => {
      cancelled = true;
      handle.release();
    };
    // `queryKey` encodes `client.resourceCacheScope`, `path`, and normalized `options?.query`.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client, path, queryKey]);

  if (!queryKey) {
    return { error: null, loading: false, url: null };
  }
  if (resolved?.key === queryKey) {
    return { error: resolved.error, loading: false, url: resolved.url };
  }
  return { error: null, loading: true, url: null };
}
