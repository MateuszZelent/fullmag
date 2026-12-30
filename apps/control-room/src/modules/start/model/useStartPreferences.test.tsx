import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { connectWorkspaceSync } from "@/kernel/resources/workspaceSync";
import { EventBus } from "@/kernel/events/EventBus";
import type { KernelEventMap } from "@/kernel/events/eventTypes";
import { ResourceInvalidationController } from "@/kernel/resources/ResourceInvalidationController";
import { resetSharedResourceRuntimeStoreForTests } from "@/kernel/resources/ResourceRuntimeStore";

import { installSimulationPreparationTestDom } from "../../../kernel/layout/simulationPreparationTestDom.test-support";
import { TELEMETRY_SETTING_KEY, UPDATE_SETTING_KEY } from "./startPreferences";
import { useStartPreferences, type StartPreferencesController } from "./useStartPreferences";

const kernel = vi.hoisted(() => ({ current: {} }));
vi.mock("@/kernel/KernelContext", () => ({ useKernel: () => kernel.current }));

const choice = (value: unknown) => ({ key: TELEMETRY_SETTING_KEY, writable: true, is_default: false, value });
const update = { key: UPDATE_SETTING_KEY, value: null, is_default: true, writable: false };

describe("Home preferences", () => {
  let restore: () => void;
  let root: Root;
  let preferences: StartPreferencesController;
  const setting = vi.fn();
  const saveSetting = vi.fn();

  function Probe() {
    preferences = useStartPreferences();
    return null;
  }

  async function mount(scope = "first") {
    const bus = new EventBus<KernelEventMap>();
    kernel.current = {
      api: { workspace: { setting, saveSetting }, resourceCacheScope: scope },
      bus,
      diagnosticRecorder: { record: vi.fn() },
      resources: new ResourceInvalidationController(bus),
    };
    await act(async () => root.render(<Probe />));
    await flush();
  }

  const flush = async () => act(async () => { await vi.advanceTimersByTimeAsync(1); });

  beforeEach(() => {
    const dom = installSimulationPreparationTestDom();
    restore = dom.restore;
    root = createRoot(document.createElement("div"));
    vi.useFakeTimers();
    setting.mockReset().mockImplementation(async (key) => key === UPDATE_SETTING_KEY ? update : choice(false));
    saveSetting.mockReset();
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    resetSharedResourceRuntimeStoreForTests();
    vi.useRealTimers();
    restore();
  });

  it("allows telemetry changes even while an optional update notice is pending or unavailable", async () => {
    let rejectUpdate!: (error: Error) => void;
    const pending = new Promise((_, reject) => { rejectUpdate = reject; });
    setting.mockImplementation((key) => key === UPDATE_SETTING_KEY ? pending : Promise.resolve(choice(true)));
    await mount();
    expect(preferences.state).toMatchObject({ kind: "ready", telemetryEnabled: true });
    await act(async () => rejectUpdate(new Error("not available")));
    expect(preferences.state).toMatchObject({ kind: "ready", telemetryEnabled: true });
  });

  it.each([choice("false"), { ...choice(true), writable: false }, { ...choice(true), key: "another" }])(
    "does not invent a writable switch from %j",
    async (raw) => {
      setting.mockImplementation(async (key) => key === TELEMETRY_SETTING_KEY ? raw : update);
      await mount();
      expect(preferences.state.kind).toBe("unavailable");
      await act(async () => { await preferences.setTelemetry(true); });
      expect(saveSetting).not.toHaveBeenCalled();
    },
  );

  it("confirms a write only on a matching response and accepts another try", async () => {
    await mount();
    saveSetting.mockResolvedValueOnce(choice("true")).mockResolvedValueOnce(choice(false));
    for (let attempt = 0; attempt < 2; attempt++) {
      await act(async () => {
        expect(await preferences.setTelemetry(true)).toMatch(/could not save/i);
      });
      await flush();
      expect(preferences.state).toMatchObject({ kind: "ready", telemetryEnabled: false });
    }
    saveSetting.mockResolvedValueOnce(choice(true));
    setting.mockRejectedValue(new Error("Connection lost after the write was acknowledged"));
    await act(async () => { expect(await preferences.setTelemetry(true)).toBeNull(); });
    await flush();
    expect(preferences.state).toMatchObject({ kind: "ready", telemetryEnabled: true });
    expect(setting).toHaveBeenCalledTimes(2);
    expect(preferences.saving).toBe(false);
  });

  it("sends a value-free hint only after acknowledgement and reads the receiving account", async () => {
    const postMessage = vi.fn();
    let receive: (event: { data: string }) => void = () => undefined;
    class Channel {
      postMessage = postMessage;
      set onmessage(handler: typeof receive) { receive = handler; }
      close() {}
    }
    Object.assign(window, { BroadcastChannel: Channel });
    await mount("account-A");
    const client = () => {
      const current = kernel.current as { api: { getBaseUrl(): string }; resources: ResourceInvalidationController };
      current.api.getBaseUrl = () => "http://localhost:8765";
      return connectWorkspaceSync(current.api, current.resources);
    };
    const closeA = client();
    saveSetting.mockRejectedValueOnce(new Error("offline")).mockResolvedValueOnce(choice(true));
    await act(async () => { await preferences.setTelemetry(true); });
    expect(postMessage).not.toHaveBeenCalled();
    await act(async () => { await preferences.setTelemetry(true); });
    expect(postMessage.mock.calls).toEqual([["telemetry"]]);
    closeA();
    await mount("account-B");
    const closeB = client();
    try {
      setting.mockClear();
      await act(async () => {
        receive({ data: "telemetry" });
        await vi.advanceTimersByTimeAsync(150);
      });
      await flush();
      expect(setting).toHaveBeenCalledTimes(1);
      expect(preferences.state).toMatchObject({ kind: "ready", telemetryEnabled: false });
    } finally { closeB(); }
  });

  it("ignores repeated input and a late response from a previous workspace", async () => {
    let finish!: (value: unknown) => void;
    saveSetting.mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    await mount();
    await act(async () => {
      void preferences.setTelemetry(true);
      void preferences.setTelemetry(true);
    });
    expect(preferences.saving).toBe(true);
    expect(saveSetting).toHaveBeenCalledOnce();
    await mount("second");
    await act(async () => finish(choice(true)));
    expect(preferences.state).toMatchObject({ kind: "ready", telemetryEnabled: false });
    expect(preferences.saving).toBe(false);
  });
});
