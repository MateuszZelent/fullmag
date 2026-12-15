// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ControlRoomApiError, type ControlRoomApi } from "@/kernel/api/ControlRoomApi";

import { microLabModule } from "@/kernel/remote/microLabModule";

import { MicroLabAccountSettings } from "./MicroLabAccountSettings";

const token = "test-only-cli-credential";
const handle = "deadbeef-0000-4000-8000-0123456789ab";
const identity = () => ({ user_id: 17, username: "test-user", expires_at_ms: Date.now() + 60_000 });
const login = () => ({ ...identity(), session_handle: handle });

function client() {
  return {
    queue: vi.fn(), chunk: vi.fn(),
    available: () => true,
    workspace: vi.fn(),
    signIn: vi.fn(async (_token: string) => login()),
    check: vi.fn(async (_handle: string) => identity()),
    signOut: vi.fn(async (_handle: string) => undefined),
  } satisfies ControlRoomApi["microLab"];
}

let root: Root;
let host: HTMLDivElement;
let api: ReturnType<typeof client>;

beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  api = client();
  await act(async () => root.render(<MicroLabAccountSettings client={api} />));
});
afterEach(async () => {
  await act(async () => root.unmount());
  microLabModule.setEnabled(false);
  host.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const input = () => host.querySelector("input")!;
async function submit(value: string) {
  input().value = value;
  await act(async () => host.querySelector("form")!.requestSubmit());
}
async function click(label: string) {
  const button = [...host.querySelectorAll("button")].find((item) => item.textContent === label);
  expect(button).toBeDefined();
  await act(async () => button!.click());
}

async function toggleModule() {
  const button = host.querySelector<HTMLButtonElement>('[role="switch"]')!;
  expect(button).not.toBeNull();
  await act(async () => button.click());
}

it("only shows an opt-in before activation and never requests credentials while disabled", async () => {
  expect(host.textContent).toContain("Enable MicroLab");
  expect(host.querySelector('[role="switch"]')?.getAttribute("aria-checked")).toBe("false");
  expect(host.querySelector("form, a, input")).toBeNull();
  expect(api.signIn).not.toHaveBeenCalled();
  expect(api.check).not.toHaveBeenCalled();
  await toggleModule();
  expect(input().type).toBe("password");
  await toggleModule();
  expect(host.querySelector("form, a, input")).toBeNull();
});

describe("MicroLab account in Home settings", () => {
  beforeEach(toggleModule);

  it("disconnects even when Settings has unmounted and never resumes when re-enabled", async () => {
    await submit(token);
    await act(async () => root.render(null));
    microLabModule.setEnabled(false);
    expect(api.signOut).toHaveBeenCalledWith(handle);
    microLabModule.setEnabled(true);
    await act(async () => root.render(<MicroLabAccountSettings client={api} />));
    expect(host.textContent).not.toContain("test-user");
    expect(api.check).not.toHaveBeenCalled();
    expect(input().value).toBe("");
  });

  it("discards and revokes a late login after disabling and re-enabling", async () => {
    const pending = Promise.withResolvers<ReturnType<typeof login>>();
    api.signIn.mockReturnValueOnce(pending.promise);
    await submit(token);
    await toggleModule();
    await toggleModule();
    await act(async () => pending.resolve(login()));
    expect(api.signOut).toHaveBeenCalledWith(handle);
    expect(host.textContent).not.toContain("test-user");
    expect(input().disabled).toBe(false);
  });

  it("links to CLI settings, clears the password on submit and keeps secrets out of the DOM and storage", async () => {
    const link = host.querySelector("a")!;
    expect(link.href).toBe("https://amucontainers.orion.zfns.eu.org/dashboard/settings/cli-tokens");
    expect(link.rel).toContain("noreferrer");
    expect(input().type).toBe("password");
    expect(input().name).toBe("");
    const pending = Promise.withResolvers<ReturnType<typeof login>>();
    api.signIn.mockReturnValueOnce(pending.promise);
    await submit(` ${token} `);
    expect(api.signIn).toHaveBeenCalledWith(token);
    expect(input().value).toBe("");
    expect(input().disabled).toBe(true);
    await act(async () => pending.resolve(login()));
    expect(host.textContent).toContain("test-user");
    expect(host.querySelector("input")).toBeNull();
    for (const secret of [token, handle]) {
      expect(host.innerHTML).not.toContain(secret);
      expect(JSON.stringify([localStorage, sessionStorage])).not.toContain(secret);
    }
    await act(async () => root.render(null));
    await act(async () => root.render(<MicroLabAccountSettings client={api} />));
    expect(api.check).toHaveBeenCalledWith(handle);
    expect(api.signIn).toHaveBeenCalledTimes(1);
    await click("Sign out");
    expect(api.signOut).toHaveBeenCalledWith(handle);
    expect(host.textContent).not.toContain("test-user");
    expect(input().value).toBe("");
  });

  it("rejects malformed entries locally, hides raw server errors and allows correction", async () => {
    await submit("bad token");
    expect(api.signIn).not.toHaveBeenCalled();
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("CLI token");
    api.signIn.mockRejectedValueOnce(new ControlRoomApiError(token, 401));
    await submit(token);
    expect(input().value).toBe("");
    expect(host.textContent).not.toContain(token);
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("rejected");
    await submit(token);
    expect(host.textContent).toContain("test-user");
  });

  it("allows retry after an outage, then clears the identity when access is denied", async () => {
    await submit(token);
    api.check.mockRejectedValueOnce(new ControlRoomApiError("secret details", 503));
    await click("Check access");
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
    expect(host.innerHTML).not.toContain("secret details");
    expect(host.textContent).toContain("test-user");
    api.check.mockRejectedValueOnce(new ControlRoomApiError("denied", 403));
    await click("Check access");
    expect(host.textContent).not.toContain("test-user");
    expect(input().value).toBe("");
  });

  it("allows retry when Fullmag rejects its own bearer before reaching MicroLab", async () => {
    await submit(token);
    api.check.mockRejectedValueOnce(new ControlRoomApiError("denied", 401, null, "unauthorized"));
    await click("Check access");
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("Fullmag API");
    expect(host.textContent).toContain("Access unconfirmed");
    await click("Check access");
    expect(api.check).toHaveBeenLastCalledWith(handle);
    expect(api.signIn).toHaveBeenCalledTimes(1);
    expect(host.textContent).toContain("Signed in");
    expect(host.querySelector('[role="alert"]')).toBeNull();
  });

  it("does not restore access after logout when a late check resolves", async () => {
    await submit(token);
    const pending = Promise.withResolvers<ReturnType<typeof identity>>();
    api.check.mockReturnValueOnce(pending.promise);
    await click("Check access");
    api.signOut.mockRejectedValueOnce(new Error(handle));
    await click("Sign out");
    await act(async () => pending.resolve(identity()));
    expect(host.textContent).not.toContain("test-user");
    expect(host.textContent).not.toContain(handle);
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("locally");
    expect(input().value).toBe("");
  });

  it.each([
    [401, "unauthorized", "Fullmag API"],
    [403, "microlab_two_fa_setup_required", "two-factor setup"],
    [403, "microlab_user_inactive", "inactive"],
    [429, "microlab_rate_limited", "Too many requests"],
    [504, "microlab_upstream_timeout", "Check your connection"],
  ] as const)("handles %s %s without retaining credentials", async (status, code, message) => {
    api.signIn.mockRejectedValueOnce(new ControlRoomApiError(token, status, null, code));
    await submit(token);
    expect(host.querySelector('[role="alert"]')?.textContent).toContain(message);
    expect(host.textContent).not.toContain(token);
    expect(input().value).toBe("");
  });

  it("clears unsubmitted input when connecting to a different API client", async () => {
    input().value = token;
    const second = client();
    await act(async () => root.render(<MicroLabAccountSettings client={second} />));
    expect(input().value).toBe("");
    expect(second.signIn).not.toHaveBeenCalled();
  });

  it("keeps sessions isolated when switching between two Fullmag clients", async () => {
    await submit(token);
    const second = client();
    await act(async () => root.render(<MicroLabAccountSettings client={second} />));
    expect(input().value).toBe("");
    expect(second.check).not.toHaveBeenCalled();
    expect(host.textContent).not.toContain("test-user");
  });

  it("expires the session with no extra requests", async () => {
    vi.useFakeTimers();
    await submit(token);
    await act(async () => vi.advanceTimersByTimeAsync(60_001));
    expect(host.textContent).toContain("expired");
    expect(host.textContent).not.toContain("test-user");
    expect(api.check).not.toHaveBeenCalled();
  });

  it("never shows a credential form for remote clients", async () => {
    await act(async () => root.render(<MicroLabAccountSettings client={{ ...api, available: () => false }} />));
    expect(host.querySelector("input")).toBeNull();
    expect(host.textContent).toContain("local");
  });
});
