import { describe, expect, it, vi } from "vitest";

import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";

import { emptyTextureWorkspaceScope, resolveTextureWorkspaceScope } from "./textureWorkspaceScope";

function apiWithCollection(collection: unknown, getScope: () => string | null = () => null): ControlRoomApi {
  return {
    getSessionScopeKey: getScope,
    sessions: { list: vi.fn(async () => collection) },
  } as unknown as ControlRoomApi;
}

describe("texture workspace scope", () => {
  it("uses the current scope without requesting another collection", async () => {
    const api = apiWithCollection({}, () => "session=a&epoch=b&request_scope_epoch=c");
    await expect(resolveTextureWorkspaceScope(api)).resolves.toBe("session=a&epoch=b&request_scope_epoch=c");
    expect(api.sessions.list).not.toHaveBeenCalled();
  });

  it("uses the unique current session advertised by the collection", async () => {
    const api = apiWithCollection({sessions: [{current: true, session_scope: "session=a&epoch=b&request_scope_epoch=c"}]});
    await expect(resolveTextureWorkspaceScope(api)).resolves.toBe("session=a&epoch=b&request_scope_epoch=c");
  });

  it("requires a server-confirmed empty workspace when no session is current", async () => {
    const api = apiWithCollection({sessions: [], empty_texture_workspace_scope: "api:7"});
    await expect(resolveTextureWorkspaceScope(api)).resolves.toBe("empty-texture=api:7");
    expect(emptyTextureWorkspaceScope(null)).toBeNull();
    await expect(resolveTextureWorkspaceScope(apiWithCollection({sessions: []}))).rejects.toThrow("confirmed");
    await expect(resolveTextureWorkspaceScope(apiWithCollection({
      sessions: [{current: true}, {current: true}], empty_texture_workspace_scope: "api:7",
    }))).rejects.toThrow("confirmed");
  });

  it("rejects a scope change while the collection is being read", async () => {
    let calls = 0;
    const api = apiWithCollection({sessions: [], empty_texture_workspace_scope: "api:7"},
      () => ++calls === 1 ? null : "session=b&epoch=c&request_scope_epoch=d");
    await expect(resolveTextureWorkspaceScope(api)).rejects.toThrow("confirmed");
  });
});
