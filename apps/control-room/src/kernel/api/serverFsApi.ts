import {
  FS_BROWSE_PATH,
  FS_DOWNLOAD_PATH,
  FS_ENTRY_PATH,
  FS_MKDIR_PATH,
  FS_READ_PATH,
  FS_RENAME_PATH,
  FS_ROOTS_PATH,
  FS_UPLOAD_PATH,
} from "./apiPaths";
import {
  normalizeUploadConflictPolicy,
  type BinaryDownloadOptions,
  type RequestOptions,
  type ServerFsBrowseQuery,
  type ServerFsBrowseResponse,
  type ServerFsDeleteQuery,
  type ServerFsDeleteResponse,
  type ServerFsEntryResource,
  type ServerFsMkdirRequest,
  type ServerFsReadQuery,
  type ServerFsReadResponse,
  type ServerFsRenameRequest,
  type ServerFsRootsQuery,
  type ServerFsRootsResponse,
  type ServerFsUploadOptions,
  type ServerFsUploadResponse,
  type StreamingUploadHandle,
  type StreamingUploadOptions,
} from "./apiTypes";
import type {
  AuthenticatedBinaryFetchOptions,
  AuthenticatedBlobResult,
  AuthenticatedQueryParams,
  BinaryDownloadResult,
} from "./authenticatedMedia";

export interface ServerFsTransport {
  requestJson<T>(
    path: string,
    options?: RequestOptions,
    params?: {
      readonly path?: Record<string, string>;
      readonly query?: AuthenticatedQueryParams;
    },
  ): Promise<T>;
  postJson<TResponse, TBody>(
    path: string,
    body: TBody,
    options?: RequestOptions,
    params?: {
      readonly path?: Record<string, string>;
      readonly query?: AuthenticatedQueryParams;
    },
  ): Promise<TResponse>;
  deleteJson<T>(
    path: string,
    options?: RequestOptions,
    params?: {
      readonly path?: Record<string, string>;
      readonly query?: AuthenticatedQueryParams;
    },
  ): Promise<T>;
  uploadMultipart<T>(
    path: string,
    formData: FormData,
    options?: StreamingUploadOptions,
  ): StreamingUploadHandle<T>;
  downloadBinaryToDevice(
    path: string,
    options?: BinaryDownloadOptions & {
      readonly pathParams?: Record<string, string>;
      readonly query?: AuthenticatedQueryParams;
    },
  ): Promise<BinaryDownloadResult>;
  fetchAuthenticatedBlob(
    path: string,
    options?: AuthenticatedBinaryFetchOptions,
  ): Promise<AuthenticatedBlobResult>;
}

export interface ServerFsApi {
  roots(
    query?: ServerFsRootsQuery,
    options?: RequestOptions,
  ): Promise<ServerFsRootsResponse>;
  browse(
    query?: ServerFsBrowseQuery,
    options?: RequestOptions,
  ): Promise<ServerFsBrowseResponse>;
  mkdir(
    request: ServerFsMkdirRequest,
    options?: RequestOptions,
  ): Promise<ServerFsEntryResource>;
  rename(
    request: ServerFsRenameRequest,
    options?: RequestOptions,
  ): Promise<ServerFsEntryResource>;
  deleteEntry(
    query: ServerFsDeleteQuery,
    options?: RequestOptions,
  ): Promise<ServerFsDeleteResponse>;
  readText(
    query: ServerFsReadQuery,
    options?: RequestOptions,
  ): Promise<ServerFsReadResponse>;
  downloadToDevice(
    path: string,
    options?: BinaryDownloadOptions,
  ): Promise<BinaryDownloadResult>;
  fetchBlob(
    path: string,
    options?: RequestOptions,
  ): Promise<AuthenticatedBlobResult>;
  upload(
    files: File | readonly File[],
    options: ServerFsUploadOptions,
  ): StreamingUploadHandle<ServerFsUploadResponse>;
}

function normalizeFilterExt(
  filterExt: string | readonly string[] | undefined,
): string | undefined {
  if (filterExt === undefined) return undefined;
  if (typeof filterExt === "string") {
    const trimmed = filterExt.trim();
    return trimmed.length > 0 ? trimmed : undefined;
  }
  const joined = filterExt
    .map((entry) => entry.trim())
    .filter((entry) => entry.length > 0)
    .join(",");
  return joined.length > 0 ? joined : undefined;
}

export function createServerFsApi(transport: ServerFsTransport): ServerFsApi {
  return {
    roots: (query = {}, options) =>
      transport.requestJson<ServerFsRootsResponse>(FS_ROOTS_PATH, options, {
        query: query.session_id ? { session_id: query.session_id } : undefined,
      }),

    browse: (query = {}, options) => {
      const normalizedExt = normalizeFilterExt(query.filter_ext);
      return transport.requestJson<ServerFsBrowseResponse>(FS_BROWSE_PATH, options, {
        query: {
          ...(query.path !== undefined ? { path: query.path } : {}),
          ...(query.include_hidden !== undefined
            ? { include_hidden: query.include_hidden }
            : {}),
          ...(normalizedExt !== undefined ? { filter_ext: normalizedExt } : {}),
          ...(query.session_id ? { session_id: query.session_id } : {}),
        },
      });
    },

    mkdir: (request, options) =>
      transport.postJson<ServerFsEntryResource, ServerFsMkdirRequest>(
        FS_MKDIR_PATH,
        request,
        options,
      ),

    rename: (request, options) =>
      transport.postJson<ServerFsEntryResource, ServerFsRenameRequest>(
        FS_RENAME_PATH,
        request,
        options,
      ),

    deleteEntry: (query, options) =>
      transport.deleteJson<ServerFsDeleteResponse>(FS_ENTRY_PATH, options, {
        query: {
          path: query.path,
          ...(query.recursive !== undefined ? { recursive: query.recursive } : {}),
        },
      }),

    readText: (query, options) =>
      transport.requestJson<ServerFsReadResponse>(FS_READ_PATH, options, {
        query: {
          path: query.path,
          ...(query.max_bytes !== undefined ? { max_bytes: query.max_bytes } : {}),
        },
      }),

    downloadToDevice: (path, options) =>
      transport.downloadBinaryToDevice(FS_DOWNLOAD_PATH, {
        ...options,
        fallbackFileName: options?.fallbackFileName ?? path.split(/[\\/]/).pop(),
        query: { path },
      }),

    fetchBlob: (path, options) =>
      transport.fetchAuthenticatedBlob(FS_DOWNLOAD_PATH, {
        ...options,
        query: { path },
      }),

    upload: (files, options) => {
      const formData = new FormData();
      formData.append("target_dir", options.targetDir);
      const normalizedPolicy = normalizeUploadConflictPolicy(
        options.conflictPolicy,
      );
      if (normalizedPolicy) {
        formData.append("conflict_policy", normalizedPolicy);
      }
      const list = Array.isArray(files) ? files : [files];
      for (const file of list) {
        formData.append("file", file, file.name);
      }
      return transport.uploadMultipart<ServerFsUploadResponse>(
        FS_UPLOAD_PATH,
        formData,
        options,
      );
    },
  };
}
