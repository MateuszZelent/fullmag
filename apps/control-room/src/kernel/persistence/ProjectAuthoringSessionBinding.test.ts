import { describe, expect, it, vi } from "vitest";

import type { ControlRoomApi } from "../api/ControlRoomApi";
import type { LiveStatusResource, SessionListResource } from "../api/apiTypes";
import { createProjectAuthoringSessionBinding } from "./ProjectAuthoringSessionBinding";

function makeCollection(): SessionListResource {
  return {
    schema_version: "2.0.0",
    sessions: [
      {
        current: true,
        name: "Session A",
        session_id: "session-a",
        status: "active",
      },
      {
        current: false,
        name: "Session B",
        session_id: "session-b",
        status: "active",
      },
    ],
  };
}

function makeStatus(sessionId: string, sessionEpoch: string, requestScopeEpoch: string): LiveStatusResource {
  return {
    session: {
      session_id: sessionId,
      session_epoch: sessionEpoch,
      request_scope_epoch: requestScopeEpoch,
    },
  } as unknown as LiveStatusResource;
}

describe("createProjectAuthoringSessionBinding", () => {
  it("verifies both default session A and non-default selected session B in a 2-session collection", async () => {
    const collection = makeCollection();

    const apiA = {
      resourceCacheScope: "scope-1",
      sessions: {
        list: vi.fn(async () => collection),
        current: {
          status: vi.fn(async () => makeStatus("session-a", "epoch-a-1", "req-1")),
        },
      },
      model: {
        scene: vi.fn(),
      },
    } as unknown as Pick<ControlRoomApi, "sessions" | "model" | "resourceCacheScope">;

    const bindingA = createProjectAuthoringSessionBinding(apiA, "proj-a", "session-a");
    await expect(bindingA.verifyCurrent()).resolves.toBeUndefined();

    const apiB = {
      resourceCacheScope: "scope-1",
      sessions: {
        list: vi.fn(async () => collection),
        current: {
          status: vi.fn(async () => makeStatus("session-b", "epoch-b-1", "req-2")),
        },
      },
      model: {
        scene: vi.fn(),
      },
    } as unknown as Pick<ControlRoomApi, "sessions" | "model" | "resourceCacheScope">;

    const bindingB = createProjectAuthoringSessionBinding(apiB, "proj-b", "session-b");
    await expect(bindingB.verifyCurrent()).resolves.toBeUndefined();
    // Re-verifying with the same pinned epoch succeeds.
    await expect(bindingB.verifyCurrent()).resolves.toBeUndefined();
  });

  it("rejects save verification when the pinned session epoch changes", async () => {
    const collection = makeCollection();
    let epoch = "epoch-b-1";

    const api = {
      resourceCacheScope: "scope-1",
      sessions: {
        list: vi.fn(async () => collection),
        current: {
          status: vi.fn(async () => makeStatus("session-b", epoch, "req-2")),
        },
      },
      model: {
        scene: vi.fn(),
      },
    } as unknown as Pick<ControlRoomApi, "sessions" | "model" | "resourceCacheScope">;

    const binding = createProjectAuthoringSessionBinding(api, "proj-b", "session-b");
    await expect(binding.verifyCurrent()).resolves.toBeUndefined();

    epoch = "epoch-b-2";
    await expect(binding.verifyCurrent()).rejects.toThrow(
      "The project's workspace changed. Save was stopped before writing a file.",
    );
  });
});
