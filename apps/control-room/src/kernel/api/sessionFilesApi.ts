import {
  PERSISTENCE_ASSET_IMPORT_FROM_SESSION_PATH,
  SESSION_FILES_DOWNLOAD_PATH,
  SESSION_FILES_MKDIR_PATH,
  SESSION_FILES_PATH,
  SESSION_FILES_READ_PATH,
  SESSION_FILES_RENAME_PATH,
  SESSION_FILES_UPLOAD_PATH,
} from "./apiPaths";
import {
  normalizeUploadConflictPolicy,
  type BinaryDownloadOptions,
  type RequestOptions,
  type SessionAssetImportFromSessionRequest,
  type SessionAssetImportFromSessionResponse,
  type SessionFileDeleteResponse,
  type SessionFileEntryResource,
  type SessionFileListResource,
  type SessionFileMkdirRequest,
  type SessionFileReadResponse,
  type SessionFileRenameRequest,
  type SessionFileUploadOptions,
  type SessionFileUploadResponse,
  type StreamingUploadHandle,
} from "./apiTypes";
import type {
  AuthenticatedBlobResult,
  BinaryDownloadResult,
} from "./authenticatedMedia";
import type { ServerFsTransport } from "./serverFsApi";

export interface SessionFilesApi {
  list(
    path?: string,
    options?: RequestOptions,
  ): Promise<SessionFileListResource>;
  upload(
    files: File | readonly File[],
    options?: SessionFileUploadOptions,
  ): StreamingUploadHandle<SessionFileUploadResponse>;
  mkdir(
    pathOrRequest: string | SessionFileMkdirRequest,
    options?: RequestOptions,
  ): Promise<SessionFileEntryResource>;
  rename(
    fromPath: string,
    toPath: string,
    options?: RequestOptions,
  ): Promise<SessionFileEntryResource>;
  deleteEntry(
    path: string,
    recursive?: boolean,
    options?: RequestOptions,
  ): Promise<SessionFileDeleteResponse>;
  readText(
    path: string,
    options?: RequestOptions,
  ): Promise<SessionFileReadResponse>;
  downloadToDevice(
    path: string,
    options?: BinaryDownloadOptions,
  ): Promise<BinaryDownloadResult>;
  fetchBlob(
    path: string,
    options?: RequestOptions,
  ): Promise<AuthenticatedBlobResult>;
  importAsset(
    request: SessionAssetImportFromSessionRequest,
    options?: RequestOptions,
  ): Promise<SessionAssetImportFromSessionResponse>;
}

export function createSessionFilesApi(
  transport: ServerFsTransport,
): SessionFilesApi {
  return {
    list: (path, options) =>
      transport.requestJson<SessionFileListResource>(
        SESSION_FILES_PATH,
        options,
        path !== undefined && path.length > 0 ? { query: { path } } : undefined,
      ),

    upload: (files, options = {}) => {
      const formData = new FormData();
      if (options.targetDir !== undefined && options.targetDir.length > 0) {
        formData.append("target_dir", options.targetDir);
      }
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
      return transport.uploadMultipart<SessionFileUploadResponse>(
        SESSION_FILES_UPLOAD_PATH,
        formData,
        options,
      );
    },

    mkdir: (pathOrRequest, options) => {
      const request: SessionFileMkdirRequest =
        typeof pathOrRequest === "string"
          ? { path: pathOrRequest }
          : pathOrRequest;
      return transport.postJson<SessionFileEntryResource, SessionFileMkdirRequest>(
        SESSION_FILES_MKDIR_PATH,
        request,
        options,
      );
    },

    rename: (fromPath, toPath, options) =>
      transport.postJson<SessionFileEntryResource, SessionFileRenameRequest>(
        SESSION_FILES_RENAME_PATH,
        { from_path: fromPath, to_path: toPath },
        options,
      ),

    deleteEntry: (path, recursive, options) =>
      transport.deleteJson<SessionFileDeleteResponse>(SESSION_FILES_PATH, options, {
        query: {
          path,
          ...(recursive !== undefined ? { recursive } : {}),
        },
      }),

    readText: (path, options) =>
      transport.requestJson<SessionFileReadResponse>(
        SESSION_FILES_READ_PATH,
        options,
        { query: { path } },
      ),

    downloadToDevice: (path, options) =>
      transport.downloadBinaryToDevice(SESSION_FILES_DOWNLOAD_PATH, {
        ...options,
        fallbackFileName: options?.fallbackFileName ?? path.split(/[\\/]/).pop(),
        query: { path },
      }),

    fetchBlob: (path, options) =>
      transport.fetchAuthenticatedBlob(SESSION_FILES_DOWNLOAD_PATH, {
        ...options,
        query: { path },
      }),

    importAsset: (request, options) =>
      transport.postJson<
        SessionAssetImportFromSessionResponse,
        SessionAssetImportFromSessionRequest
      >(PERSISTENCE_ASSET_IMPORT_FROM_SESSION_PATH, request, options),
  };
}
