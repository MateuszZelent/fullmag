import { afterEach, describe, expect, it, vi } from "vitest";

import {
  API_CONTRACT_VERSION_HEADER,
  EXPECTED_API_CONTRACT_VERSION,
  SESSION_FILES_PATH,
} from "./apiPaths";
import { parseContentDispositionFileName } from "./authenticatedMedia";
import {
  ControlRoomApi,
  ControlRoomApiError,
  isSessionArchiveRequiresImportError,
} from "./ControlRoomApi";
import { RealtimeInvalidationBridge } from "../realtime/RealtimeInvalidationBridge";
import { ResourceInvalidationController } from "../resources/ResourceInvalidationController";
import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";

interface RecordedXhr {
  aborted: boolean;
  body: unknown;
  headers: Record<string, string>;
  method: string;
  onabort: (() => void) | null;
  onerror: (() => void) | null;
  onload: (() => void) | null;
  responseHeaders: Record<string, string>;
  responseText: string;
  status: number;
  upload: {
    onprogress: ((event: { lengthComputable: boolean; loaded: number; total: number }) => void) | null;
  };
  url: string;
  withCredentials: boolean;
}

function stubFakeXhr(onSend: (xhr: RecordedXhr) => void) {
  const instances: RecordedXhr[] = [];

  class FakeXmlHttpRequest {
    aborted = false;
    body: unknown = null;
    headers: Record<string, string> = {};
    method = "";
    onabort: (() => void) | null = null;
    onerror: (() => void) | null = null;
    onload: (() => void) | null = null;
    responseHeaders: Record<string, string> = {};
    responseText = "";
    status = 200;
    upload = { onprogress: null };
    url = "";
    withCredentials = false;

    open(method: string, url: string) {
      this.method = method;
      this.url = url;
    }

    setRequestHeader(name: string, value: string) {
      this.headers[name.toLowerCase()] = value;
    }

    getResponseHeader(name: string): string | null {
      return this.responseHeaders[name.toLowerCase()] ?? null;
    }

    abort() {
      this.aborted = true;
      this.onabort?.();
    }

    send(body: unknown) {
      this.body = body;
      instances.push(this);
      onSend(this);
    }
  }

  vi.stubGlobal("XMLHttpRequest", FakeXmlHttpRequest);
  return instances;
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("ControlRoomApi streaming multipart uploads, authenticated downloads, and realtime session_files", () => {
  it("streams session file uploads via XHR with Bearer token, session path rewriting, progress events, and contract headers", async () => {
    const progressEvents: Array<{ loaded: number; total: number | null; fraction: number | null }> = [];
    const instances = stubFakeXhr((xhr) => {
      xhr.upload.onprogress?.({ lengthComputable: true, loaded: 50, total: 100 });
      xhr.upload.onprogress?.({ lengthComputable: true, loaded: 100, total: 100 });
      xhr.status = 201;
      xhr.responseHeaders["content-type"] = "application/json";
      xhr.responseHeaders["x-request-id"] = "req-upload-1";
      xhr.responseText = JSON.stringify({
        session_dir: "/scratch/sessions/sess-9",
        session_files_revision: 2,
        session_id: "sess-9",
        uploaded: [
          {
            absolute_path: "/scratch/sessions/sess-9/inputs/mesh.stl",
            kind: "mesh",
            name: "mesh.stl",
            relative_path: "inputs/mesh.stl",
            renamed_from: null,
            sha256: "abc123",
            size_bytes: 100,
          },
        ],
      });
      xhr.onload?.();
    });

    const api = new ControlRoomApi({
      authToken: "remote-token-xyz",
      baseUrl: "https://pcss.example.org",
      credentialsMode: "include",
      expectedApiInstance: null,
      sessionId: "sess-9",
    });

    const file = new File([new Uint8Array(100)], "mesh.stl", {
      type: "application/octet-stream",
    });
    const handle = api.sessionFiles.upload(file, {
      conflictPolicy: "rename",
      onProgress: (event) => progressEvents.push(event),
      targetDir: "inputs",
    });

    const response = await handle.promise;
    expect(response.session_files_revision).toBe(2);
    expect(response.uploaded[0]?.relative_path).toBe("inputs/mesh.stl");

    expect(instances).toHaveLength(1);
    const xhr = instances[0];
    expect(xhr.method).toBe("POST");
    expect(xhr.url).toBe("https://pcss.example.org/v2/sessions/sess-9/files/upload");
    expect(xhr.withCredentials).toBe(true);
    expect(xhr.headers.authorization).toBe("Bearer remote-token-xyz");
    expect(xhr.headers[API_CONTRACT_VERSION_HEADER]).toBe(EXPECTED_API_CONTRACT_VERSION);
    expect(xhr.headers["x-request-id"]).toBeTruthy();
    expect(progressEvents).toEqual([
      { fraction: 0.5, loaded: 50, total: 100 },
      { fraction: 1, loaded: 100, total: 100 },
    ]);
  });

  it("aborts in-flight XHR uploads cleanly and surfaces 422 staged_import_token errors", async () => {
    stubFakeXhr(() => {
      // Never completes until aborted
    });

    const api = new ControlRoomApi({
      authToken: "token-1",
      baseUrl: "https://pcss.example.org",
      expectedApiInstance: null,
    });
    const file = new File(["bytes"], "huge.fms");
    const handle = api.fs.upload(file, { targetDir: "/scratch" });
    handle.abort();
    await expect(handle.promise).rejects.toMatchObject({ name: "AbortError" });

    stubFakeXhr((xhr) => {
      xhr.status = 422;
      xhr.responseText = JSON.stringify({
        archive_kind: "session",
        code: "session_archive_requires_import",
        error: "session_archive_requires_import",
        message: "Use session import instead.",
        server_path: null,
        staged_import_token: "stage-token-99",
      });
      xhr.onload?.();
    });

    const projectHandle = api.persistence.projects.uploadArchive(file, {
      open: true,
    });
    let caught: unknown = null;
    try {
      await projectHandle.promise;
    } catch (error) {
      caught = error;
    }
    expect(isSessionArchiveRequiresImportError(caught)).toBe(true);
    if (isSessionArchiveRequiresImportError(caught)) {
      expect(caught.details.staged_import_token).toBe("stage-token-99");
    }
  });

  it("downloads binaries via authenticated fetch without placing tokens in URLs", async () => {
    const fetchMock = vi.fn(async () => {
      return new Response(new Uint8Array([1, 2, 3, 4]), {
        headers: {
          "content-disposition": "attachment; filename*=UTF-8''my%20project.fms",
          "content-type": "application/zip",
          [API_CONTRACT_VERSION_HEADER]: EXPECTED_API_CONTRACT_VERSION,
        },
        status: 200,
      });
    });

    const clickedAnchors: Array<{ download: string; href: string }> = [];
    const createObjectURL = vi.fn(() => "blob:mock-download-url");
    const revokeObjectURL = vi.fn();
    vi.stubGlobal("URL", Object.assign(URL, { createObjectURL, revokeObjectURL }));
    vi.stubGlobal("document", {
      body: {
        appendChild: vi.fn(),
      },
      createElement: vi.fn(() => {
        const anchor = {
          click: () => {
            clickedAnchors.push({ download: anchor.download, href: anchor.href });
          },
          download: "",
          href: "",
          parentNode: { removeChild: vi.fn() },
          rel: "",
          style: { display: "" },
        };
        return anchor;
      }),
    });

    const api = new ControlRoomApi({
      authToken: "secret-bearer",
      baseUrl: "https://pcss.example.org",
      expectedApiInstance: null,
      fetchImpl: fetchMock,
    });

    const result = await api.persistence.projects.downloadArchive({
      path: "/scratch/my project.fms",
    });

    expect(result.fileName).toBe("my project.fms");
    expect(result.byteLength).toBe(4);
    expect(clickedAnchors).toEqual([
      { download: "my project.fms", href: "blob:mock-download-url" },
    ]);
    expect(fetchMock).toHaveBeenCalledOnce();
    const [calledUrl, calledInit] = fetchMock.mock.calls[0] as unknown as [string, RequestInit];
    expect(calledUrl).not.toContain("secret-bearer");
    expect(new Headers(calledInit.headers).get("authorization")).toBe("Bearer secret-bearer");
  });

  it("parses Content-Disposition filenames safely and passes purge_files on session delete", async () => {
    expect(parseContentDispositionFileName('attachment; filename="demo.fms"')).toBe(
      "demo.fms",
    );
    expect(
      parseContentDispositionFileName("attachment; filename*=UTF-8''%2Fetc%2Fpasswd"),
    ).toBe("passwd");

    const fetchMock = vi.fn(
      async () =>
        new Response(null, {
          headers: { [API_CONTRACT_VERSION_HEADER]: EXPECTED_API_CONTRACT_VERSION },
          status: 204,
        }),
    );
    const api = new ControlRoomApi({
      baseUrl: "https://pcss.example.org",
      expectedApiInstance: null,
      fetchImpl: fetchMock,
    });

    await api.sessions.delete("sess-42", { purgeFiles: true });
    const [url] = fetchMock.mock.calls[0] as unknown as [string];
    expect(url).toContain("/v2/sessions/sess-42");
    expect(url).toContain("purge_files=true");

    // Verify setAuthToken notifies listeners and updates getAuthToken()
    const seenTokens: Array<string | null> = [];
    const unsubscribe = api.subscribeAuthToken((token) => seenTokens.push(token));
    api.setAuthToken("next-token");
    api.setAuthToken(null);
    unsubscribe();
    expect(seenTokens).toEqual(["next-token", null]);
    expect(new ControlRoomApiError("x", 401).status).toBe(401);
  });

  it("invalidates SESSION_FILES_PATH prefix on realtime session_files batch changes", () => {
    const bus = new EventBus<KernelEventMap>();
    const resources = new ResourceInvalidationController(bus);
    const invalidatePrefixSpy = vi.spyOn(resources, "invalidatePrefix");
    const bridge = new RealtimeInvalidationBridge(resources, {
      bus,
      scheduleFlush: (flush) => {
        flush();
        return () => undefined;
      },
    });

    const handled = bridge.handleEvent({
      payload: {
        changes: [
          {
            change_kind: "updated",
            recommended_fetch: SESSION_FILES_PATH,
            resource: "session_files",
            revision: 7,
          },
        ],
      },
      seq: 1,
      session_id: "sess-1",
      type: "resource.batch_changed",
    });

    expect(handled).toBe(true);
    expect(invalidatePrefixSpy).toHaveBeenCalledWith(SESSION_FILES_PATH, 7);
  });
});
