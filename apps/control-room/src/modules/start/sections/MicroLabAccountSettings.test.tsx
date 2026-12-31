// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ControlRoomApiError, type ControlRoomApi } from "@/kernel/api/ControlRoomApi";

import { MicroLabResume } from "@/kernel/resources/microLabResume";
import { useRestoreMicroLab } from "@/kernel/resources/useMicroLabSession";
import { microLabModule } from "@/kernel/remote/microLabModule";

import { MicroLabAccountSettings } from "./MicroLabAccountSettings";

const token = "test-only-cli-credential";
const handle = "deadbeef-0000-4000-8000-0123456789ab";
const identity = () => ({ user_id: 17, username: "test-user", expires_at_ms: Date.now() + 60_000 });
const login = () => ({ ...identity(), session_handle: handle });

function client() {
  return {
    resumeTarget: (): string | null => null,
    device: vi.fn(async () => ({ available: false, host_token_saved: false, can_resume: false })),
    configureDevice: vi.fn(async () => ({ available: false, host_token_saved: false, can_resume: false })),
    deviceLogin: vi.fn(async (): Promise<ReturnType<typeof login> | null> => null),
    queue: vi.fn(),
    chunk: vi.fn(),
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
  microLabModule.applyDeviceStatus({ available: false, host_token_saved: false, can_resume: false });
  microLabModule.setEnabled(false);
  host.remove();
  vi.restoreAllMocks();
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

async function confirmAccessChange(label: string) {
  await click(label);
  const dialog = document.querySelector('[role="alertdialog"]');
  expect(dialog).not.toBeNull();
  const confirm = dialog!.querySelector<HTMLButtonElement>('[data-slot="alert-dialog-action"]');
  await act(async () => confirm!.click());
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

it("offers Home navigation only when enabled and supplied by the settings host", async () => {
  const onOpenMicroLab = vi.fn();
  await act(async () => root.render(
    <MicroLabAccountSettings client={api} onOpenMicroLab={onOpenMicroLab} />,
  ));
  expect(host.querySelector(".fm-ml-open")).toBeNull();
  await toggleModule();
  const open = host.querySelector<HTMLButtonElement>(".fm-ml-open");
  expect(open?.textContent).toContain("Open MicroLab");
  await act(async () => open!.click());
  expect(onOpenMicroLab).toHaveBeenCalledOnce();
  await act(async () => root.render(<MicroLabAccountSettings client={api} />));
  expect(host.querySelector(".fm-ml-open")).toBeNull();
});

describe("MicroLab account in Home settings", () => {
  beforeEach(toggleModule);

  it("keeps the session active when sign-out is cancelled", async () => {
    await submit(token);
    await click("Sign out");
    expect(api.signOut).not.toHaveBeenCalled();
    const cancel = document.querySelector<HTMLButtonElement>('[data-slot="alert-dialog-cancel"]')!;
    await act(async () => cancel.click());
    expect(api.signOut).not.toHaveBeenCalled();
    expect(host.textContent).toContain("test-user");
  });

  it("pauses without signing out when Settings unmounts and retains the session when re-enabled", async () => {
    await submit(token);
    await act(async () => root.render(null));
    microLabModule.setEnabled(false);
    expect(api.signOut).not.toHaveBeenCalled();
    microLabModule.setEnabled(true);
    await act(async () => root.render(<MicroLabAccountSettings client={api} />));
    expect(api.check).toHaveBeenCalledWith(handle);
    expect(api.signOut).not.toHaveBeenCalled();
  });

  it("persists shared enablement without signing out an active account", async () => {
    const base = {
      available: true,
      host_token_saved: true,
      can_resume: true,
      preferences: {
        module_enabled: true,
        remember_on_host: true,
        auto_sign_in: true,
        profile_revision: "a".repeat(32),
      },
    };
    api.resumeTarget = () => "http://127.0.0.1:3281";
    let latestDevice = base;
    api.device.mockImplementation(async () => latestDevice);
    api.configureDevice.mockImplementation(async (settings) => {
      latestDevice = {
        ...base,
        preferences: { ...settings, profile_revision: "b".repeat(32) },
      };
      return latestDevice;
    });
    microLabModule.applyDeviceStatus(base);
    await act(async () => root.render(<MicroLabAccountSettings client={api} />));
    await submit(token);
    expect(host.textContent).toContain("test-user");

    const remember = host.querySelector<HTMLButtonElement>('.fm-start-account__profile-settings [role="switch"]')!;
    expect(remember.disabled).toBe(true);
    await act(async () => remember.click());
    expect(api.configureDevice).not.toHaveBeenCalled();
    expect(host.textContent).toContain("Forget saved host token");

    const enabledSwitch = host.querySelector<HTMLButtonElement>('[role="switch"]')!;
    await act(async () => enabledSwitch.click());
    expect(api.configureDevice).toHaveBeenCalledWith(expect.objectContaining({ module_enabled: false }));
    expect(api.signOut).not.toHaveBeenCalled();
    expect({
      enabled: microLabModule.getSnapshot(),
      profileEnabled: microLabModule.profileSettings()?.module_enabled,
    }).toEqual({ enabled: false, profileEnabled: false });

    await act(async () => enabledSwitch.click());
    expect(api.configureDevice).toHaveBeenLastCalledWith(expect.objectContaining({ module_enabled: true }));
    expect(api.check).toHaveBeenCalledWith(handle);
    expect(api.signOut).not.toHaveBeenCalled();
  });

  it("discards a late login after disabling and re-enabling without global logout", async () => {
    const pending = Promise.withResolvers<ReturnType<typeof login>>();
    api.signIn.mockReturnValueOnce(pending.promise);
    await submit(token);
    await toggleModule();
    await toggleModule();
    await act(async () => pending.resolve(login()));
    expect(api.signOut).not.toHaveBeenCalled();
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
    await confirmAccessChange("Sign out");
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

  it("distinguishes a starting Fullmag API from a MicroLab outage and permits a manual retry", async () => {
    api.signIn.mockRejectedValueOnce(new ControlRoomApiError("Bad Gateway", 502, null, "API_UNAVAILABLE"));
    await submit(token);
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("Fullmag API");
    expect(host.textContent).not.toContain("rejected");
    expect(input().value).toBe("");
    expect(input().disabled).toBe(false);
    expect(api.signIn).toHaveBeenCalledTimes(1);

    api.signIn.mockRejectedValueOnce(new ControlRoomApiError(token, 503, null, "microlab_upstream_unavailable"));
    await submit(token);
    expect(host.querySelector('[role="alert"]')?.textContent).toContain("MicroLab is temporarily unavailable");
    expect(host.innerHTML).not.toContain(token);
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
    await confirmAccessChange("Sign out");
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
    [504, "microlab_upstream_timeout", "MicroLab is temporarily unavailable"],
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

  it("disables Sign in when empty with DisabledReason, toggles password visibility, and supports host token vault actions", async () => {
    const localApi = {
      ...client(),
      resumeTarget: () => "http://127.0.0.1:3241",
      device: vi.fn(async () => ({
        available: true,
        host_token_saved: true,
        can_resume: true,
      })),
    };
    await act(async () => root.render(<MicroLabAccountSettings client={localApi} />));

    const submitBtn = () => host.querySelector<HTMLButtonElement>('button[type="submit"]')!;
    expect(submitBtn().disabled).toBe(true);
    expect(host.querySelector("[data-disabled-reason]")?.textContent).toContain(
      "Paste your MicroLab CLI token",
    );

    // Accessible Enable MicroLab Switch label + zero premature :invalid state before interaction
    const switchEl = host.querySelector<HTMLButtonElement>('[role="switch"]')!;
    const labelId = switchEl.getAttribute("aria-labelledby")!;
    expect(labelId).toBeTruthy();
    expect(document.getElementById(labelId)?.textContent).toBe("Enable MicroLab");
    expect(input().required).toBe(false);
    expect(input().matches(":invalid")).toBe(false);
    expect(input().getAttribute("aria-invalid")).toBeNull();

    // Password visibility toggle
    const toggleReveal = host.querySelector<HTMLButtonElement>('[aria-label="Show CLI token"]')!;
    expect(toggleReveal.getAttribute("aria-pressed")).toBe("false");
    await act(async () => toggleReveal.click());
    expect(input().type).toBe("text");
    expect(
      host.querySelector<HTMLButtonElement>('[aria-label="Hide CLI token"]')?.getAttribute("aria-pressed"),
    ).toBe("true");
    expect(host.textContent).toContain("Displays your CLI token as plain text on screen.");

    // Controlled typing enables Sign in and sends rememberOnHost: true by default on local host
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    await act(async () => {
      setter?.call(input(), token);
      input().dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(host.querySelector<HTMLButtonElement>('button[type="submit"]')?.disabled).toBe(false);

    // A temporary sign-in cannot implicitly discard a different window's saved access.
    const remember = host.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
    await act(async () => remember.click());
    expect(submitBtn().disabled).toBe(true);
    expect(host.textContent).toContain("To sign in temporarily");
    await submit(token);
    expect(localApi.signIn).not.toHaveBeenCalled();
    await click("Forget saved host token");
    const dialog = document.querySelector('[role="alertdialog"]')!;
    expect(dialog.textContent).toContain("all local Fullmag instances");
    const cancel = dialog.querySelector<HTMLButtonElement>('[data-slot="alert-dialog-cancel"]')!;
    await act(async () => cancel.click());
    expect(localApi.signOut).not.toHaveBeenCalled();

    // Saved host token banner offers 1-click resume and forget
    expect(host.textContent).toContain("Host token saved");
    localApi.device.mockResolvedValueOnce({
      available: true,
      host_token_saved: false,
      can_resume: false,
    });
    await confirmAccessChange("Forget saved host token");
    expect(localApi.signOut).toHaveBeenCalledWith(null, { forgetHost: true });
    expect(host.textContent).not.toContain("Resume with saved host token");
    expect(submitBtn().disabled).toBe(false);
    await submit(token);
    expect(localApi.signIn).toHaveBeenCalledWith(token, { rememberOnHost: false });
  });

  it("refreshes saved access after another instance prevents a temporary login", async () => {
    const localApi = {
      ...client(),
      resumeTarget: () => "http://127.0.0.1:3241",
      device: vi.fn(async () => ({ available: true, host_token_saved: false, can_resume: false })),
    };
    const oldStatus = { available: true, host_token_saved: false, can_resume: false };
    let finishInitialProbe!: () => void;
    localApi.device.mockImplementationOnce(() => new Promise((resolve) => {
      finishInitialProbe = () => resolve(oldStatus);
    }));
    await act(async () => root.render(<MicroLabAccountSettings client={localApi} />));
    localApi.signIn.mockRejectedValueOnce(
      new ControlRoomApiError("conflict", 409, null, "microlab_saved_login_conflict"),
    );
    localApi.device.mockResolvedValue({ available: true, host_token_saved: true, can_resume: true });
    await act(async () => host.querySelector<HTMLInputElement>('input[type="checkbox"]')!.click());
    await submit(token);
    expect(host.textContent).toContain("Resume with saved host token");
    expect(host.textContent).toContain("already saved");
    await act(async () => finishInitialProbe());
    expect(host.textContent).toContain("Resume with saved host token");
    expect(input().value).toBe("");
    expect(localApi.signOut).not.toHaveBeenCalled();
  });
});

describe("Reopening a local window", () => {
  function Window() {
    useRestoreMicroLab(api);
    return <MicroLabAccountSettings client={api} />;
  }

  beforeEach(() => {
    api = client();
    api.resumeTarget = () => "http://127.0.0.1:3281";
    vi.spyOn(MicroLabResume.prototype, "read").mockImplementation(async () => ({
      userId: 17, handle, expires: Date.now() + 60_000,
      tabs: [{ taskId: 40, sessionId: null }],
    }));
    api.queue.mockResolvedValue({
      operation: "catalog",
      workers: [{ id: 40, status: "PENDING" }],
    });
  });

  async function reopen() {
    await act(async () => root.render(<Window />));
    expect(api.check).not.toHaveBeenCalled();
    await toggleModule();
  }

  it("resumes a local device grant once without tabs or a second CLI exchange", async () => {
    vi.mocked(MicroLabResume.prototype.read).mockResolvedValue(null);
    api.deviceLogin.mockResolvedValue(login());
    await act(async () => root.render(<Window />));
    expect(api.deviceLogin).not.toHaveBeenCalled();
    await toggleModule();
    expect(api.deviceLogin).toHaveBeenCalledTimes(1);
    expect(host.textContent).toContain("test-user");
    expect(api.queue).not.toHaveBeenCalled();
    expect(api.signIn).not.toHaveBeenCalled();
    await confirmAccessChange("Sign out");
    await act(async () => { window.dispatchEvent(new Event("online")); });
    expect(api.deviceLogin).toHaveBeenCalledTimes(1);
    expect(input().value).toBe("");
  });

  it("rebinds pending tabs to a new device handle only for the same verified account", async () => {
    api.check.mockRejectedValue(new ControlRoomApiError("restart", 401, null, "microlab_session_invalid"));
    api.deviceLogin.mockResolvedValue({ ...login(), session_handle: "new-device-handle" });
    await reopen();
    expect(api.queue.mock.calls.map(call => call.slice(0, 2))).toEqual([["new-device-handle", { operation: "catalog" }]]);
    expect(api.signIn).not.toHaveBeenCalled();
  });

  it("never passes another account the saved tasks after a restart", async () => {
    api.check.mockRejectedValue(new ControlRoomApiError("restart", 401, null, "microlab_session_invalid"));
    api.deviceLogin.mockResolvedValue({ ...login(), user_id: 18 });
    await reopen();
    expect(api.deviceLogin).toHaveBeenCalledTimes(1);
    expect(api.queue).not.toHaveBeenCalled();
    expect(input().value).toBe("");
  });

  it("does not restore access if the module is disabled during device login", async () => {
    vi.mocked(MicroLabResume.prototype.read).mockResolvedValue(null);
    const pending = Promise.withResolvers<ReturnType<typeof login>>();
    api.deviceLogin.mockReturnValue(pending.promise);
    await reopen();
    await toggleModule();
    await act(async () => pending.resolve(login()));
    expect(api.deviceLogin).toHaveBeenCalledTimes(1);
    expect(api.queue).not.toHaveBeenCalled();
    expect(host.textContent).not.toContain("test-user");
  });

  it("revalidates once and resumes polling without replaying sign-in or enqueue", async () => {
    await reopen();
    await act(async () => { window.dispatchEvent(new Event("online")); });
    expect(api.check).toHaveBeenCalledExactlyOnceWith(handle);
    expect(api.signIn).not.toHaveBeenCalled();
    expect(api.queue.mock.calls.map((call) => call[1])).toEqual([{ operation: "catalog" }]);
    expect(host.textContent).toContain("test-user");
    expect(host.textContent).not.toContain(handle);
    await confirmAccessChange("Sign out");
    expect(api.signOut).toHaveBeenCalledWith(handle);
    expect(input().value).toBe("");
  });

  it("rejects a saved handle that now belongs to another account", async () => {
    api.check.mockResolvedValue({ ...identity(), user_id: 18 });
    await reopen();
    expect(api.queue).not.toHaveBeenCalled();
    expect(input().value).toBe("");
  });

  it("ignores a verification completed after disabling the module", async () => {
    let finish!: (account: ReturnType<typeof identity>) => void;
    api.check.mockReturnValue(new Promise((resolve) => { finish = resolve; }));
    await reopen();
    expect(api.check).toHaveBeenCalledWith(handle);
    await toggleModule();
    await act(async () => finish(identity()));
    expect(api.queue).not.toHaveBeenCalled();
    expect(host.textContent).not.toContain("test-user");
  });

  it("retries a transient identity lookup only when back online", async () => {
    api.check.mockRejectedValueOnce(new ControlRoomApiError("unavailable", 503));
    await reopen();
    expect(api.queue).not.toHaveBeenCalled();
    await act(async () => { window.dispatchEvent(new Event("online")); });
    expect(api.check).toHaveBeenCalledTimes(2);
    expect(api.queue).toHaveBeenCalledTimes(1);
  });

  it("stops polling and asks for a token when the service revokes access", async () => {
    vi.useFakeTimers();
    api.queue.mockRejectedValue(new ControlRoomApiError("expired", 401, null, "microlab_session_expired"));
    await reopen();
    await act(async () => vi.advanceTimersByTimeAsync(15_000));
    expect(api.queue).toHaveBeenCalledTimes(1);
    expect(host.textContent).toContain("Sign in again");
    expect(input().value).toBe("");
  });
});
