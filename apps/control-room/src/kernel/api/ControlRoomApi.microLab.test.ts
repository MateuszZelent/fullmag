import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { microLabModule } from "../remote/microLabModule";

import { ControlRoomApi } from "./ControlRoomApi";
import { RequestDiagnosticsController } from "./RequestDiagnosticsController";

const cliToken = "test-only-cli-credential";
const handle = "deadbeef-0000-4000-8000-0123456789ab";
const identity = { user_id: 17, username: "test-user", expires_at_ms: 2_000_000_000_000 };

describe("MicroLab through the Fullmag API", () => {
  beforeEach(() => microLabModule.setEnabled(true));
  afterEach(() => microLabModule.setEnabled(false));

  it("blocks MicroLab operations when disabled while allowing local session cleanup", async () => {
    microLabModule.setEnabled(false);
    const fetchImpl = vi.fn(async () =>
      Response.json({ signed_out: true }, { headers: { "x-api-contract-version": "1.0.0" } }));
    const api = new ControlRoomApi({ baseUrl: "http://localhost:3217", fetchImpl });
    await expect(api.microLab.signIn(cliToken)).rejects.toMatchObject({ status: 403 });
    await expect(api.microLab.check(handle)).rejects.toMatchObject({ status: 403 });
    expect(fetchImpl).not.toHaveBeenCalled();
    await api.microLab.signOut(handle);
    expect(fetchImpl).toHaveBeenCalledTimes(1);
  });

  it("probes only an enabled same-origin loopback client for a device grant", async () => {
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL, _init?: RequestInit) =>
      new Response(null, { status: 204, headers: { "x-api-contract-version": "1.0.0" } }));
    const baseUrl = "http://127.0.0.1:3281";
    vi.stubGlobal("window", { location: new URL(baseUrl) });
    try {
      const current = new ControlRoomApi({ baseUrl, fetchImpl });
      const foreign = new ControlRoomApi({ baseUrl: "http://127.0.0.1:3282", fetchImpl, allowLocalAuthoringPin: true });
      await expect(foreign.microLab.deviceLogin()).resolves.toBeNull();
      microLabModule.setEnabled(false);
      await expect(current.microLab.deviceLogin()).rejects.toMatchObject({ status: 403 });
      expect(fetchImpl).not.toHaveBeenCalled();
      microLabModule.setEnabled(true);
      await expect(current.microLab.deviceLogin()).resolves.toBeNull();
      expect(fetchImpl).toHaveBeenCalledTimes(1);
      const [, init] = fetchImpl.mock.calls[0]!;
      expect(init?.method).toBe("POST");
      expect(await new Response(init?.body).json()).toEqual({ device_login: true });
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("keeps Fullmag auth separate and sends only the handle after login", async () => {
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
      const result = init?.method === "POST"
        ? { ...identity, session_handle: handle }
        : init?.method === "GET" ? identity : { signed_out: true };
      return Response.json(result, { headers: { "x-api-contract-version": "1.0.0" } });
    });
    const diagnostics = new RequestDiagnosticsController();
    const api = new ControlRoomApi({
      baseUrl: "http://localhost:3217",
      authToken: "fullmag-test",
      diagnostics,
      fetchImpl,
    });
    const login = await api.microLab.signIn(cliToken);
    expect(login).toEqual({ ...identity, session_handle: handle });
    expect(await api.microLab.check(login.session_handle)).toEqual(identity);
    await api.microLab.signOut(login.session_handle);
    expect(fetchImpl.mock.calls.map(([, init]) => init?.method)).toEqual(["POST", "GET", "DELETE"]);
    expect(diagnostics.list().length).toBeGreaterThan(0);
    for (const secret of [cliToken, handle, "fullmag-test"]) {
      expect(JSON.stringify(diagnostics.list())).not.toContain(secret);
    }
    for (const [url, init] of fetchImpl.mock.calls) {
      expect(String(url)).toBe("http://localhost:3217/v2/platform/microlab/session");
      const headers = new Headers(init?.headers);
      expect(headers.get("authorization")).toBe("Bearer fullmag-test");
      expect(headers.get("x-fullmag-session-scope")).toBeNull();
      expect(init?.redirect).toBe("error");
      expect(init?.cache).toBe("no-store");
      if (init?.method === "POST") {
        expect(headers.has("x-fullmag-microlab-session")).toBe(false);
        expect(await new Response(init.body).json()).toEqual({ cli_token: cliToken });
      } else {
        expect(init?.body).toBeUndefined();
        expect(headers.get("x-fullmag-microlab-session")).toBe(handle);
      }
    }
  });

  it("reads Fullmag activity through a single authenticated, uncached GET", async () => {
    const data = { sessions: [], tasks: [], tasks_available: false };
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL, _init?: RequestInit) =>
      Response.json(data, { headers: { "x-api-contract-version": "1.0.0" } }));
    const api = new ControlRoomApi({ baseUrl: "http://localhost:3217", fetchImpl });
    expect(await api.microLab.workspace(handle)).toEqual(data);
    expect(fetchImpl).toHaveBeenCalledTimes(1);
    const [url, init] = fetchImpl.mock.calls[0]!;
    expect(String(url)).toBe("http://localhost:3217/v2/platform/microlab/workspace");
    expect(init).toMatchObject({ method: "GET", cache: "no-store", redirect: "error" });
    expect(new Headers(init?.headers).get("x-fullmag-microlab-session")).toBe(handle);
    microLabModule.setEnabled(false);
    await expect(api.microLab.workspace(handle)).rejects.toMatchObject({ status: 403 });
    expect(fetchImpl).toHaveBeenCalledTimes(1);
  });

  it.each(["https://other.invalid", "http://localhost:3434"])(
    "does not forward credentials to an explicitly remote Fullmag connection (%s)",
    async (baseUrl) => {
      const fetchImpl = vi.fn();
      const api = new ControlRoomApi({ baseUrl, fetchImpl, allowLocalAuthoringPin: false, allowLocalBridgeCapability: false });
      expect(api.microLab.available()).toBe(false);
      await expect(api.microLab.signIn(cliToken)).rejects.toMatchObject({ status: 403 });
      await expect(api.microLab.check(handle)).rejects.toMatchObject({ status: 403 });
      await expect(api.microLab.workspace(handle)).rejects.toMatchObject({ status: 403 });
      await expect(api.microLab.signOut(handle)).rejects.toMatchObject({ status: 403 });
      expect(fetchImpl).not.toHaveBeenCalled();
    },
  );
});

it("sends a queue command and a binary read through the local handle without exposing the worker grant", async () => {
  microLabModule.setEnabled(true);
  try {
    const headers = {"x-api-contract-version":"1.0.0"};
    const fetchImpl = vi.fn(async (_url: RequestInfo | URL, init?: RequestInit) => {
      expect(new Headers(init?.headers).get("x-fullmag-microlab-session")).toBe(handle);
      expect(init?.redirect).toBe("error");
      expect(init?.cache).toBe("no-store");
      return String(_url).endsWith("/chunk")
        ? new Response(new Uint8Array([0,255]), {headers:{...headers,"content-type":"application/octet-stream"}})
        : Response.json({operation:"catalog",enabled:true,projects:[],workers:[]},{headers});
    });
    const api = new ControlRoomApi({baseUrl:"http://localhost:3217",fetchImpl});
    expect(await api.microLab.queue(handle, {operation:"catalog"})).toMatchObject({enabled:true});
    const bytes=await api.microLab.chunk(handle,{task_id:1,version:"a".repeat(64),path:"results/c",offset:0});
    expect(new Uint8Array(bytes)).toEqual(new Uint8Array([0,255]));
    expect(fetchImpl).toHaveBeenCalledTimes(2);
    microLabModule.setEnabled(false);
    await expect(api.microLab.queue(handle,{operation:"catalog"})).rejects.toMatchObject({status:403});
  } finally { microLabModule.setEnabled(false); }
});
