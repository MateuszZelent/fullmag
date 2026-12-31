import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  resetBridgedDesktopOriginForTests,
  setBridgedDesktopOrigin,
} from "../api/apiRuntimeTarget";
import {
  INSTANCE_TAB_FRAME_NAME,
  INSTANCE_TABS_STORAGE_KEY,
  MAX_MOUNTED_FRAMES,
  instanceOrigin,
  isPeerInstancePort,
  instanceTabs,
  isEmbeddedInstanceTab,
} from "./instanceTabs";

function memoryStorage(initial: Record<string, string> = {}) {
  const values = new Map(Object.entries(initial));
  return {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => void values.set(key, value),
    values,
  };
}

describe("instanceTabs", () => {
  beforeEach(() => instanceTabs.resetForTests());
  afterEach(() => vi.unstubAllGlobals());

  it("restores each page independently after edits in two windows", () => {
    const localStorage = memoryStorage();
    const a = memoryStorage();
    const b = memoryStorage();
    const visit = (sessionStorage: ReturnType<typeof memoryStorage>) => {
      vi.stubGlobal("window", { localStorage, sessionStorage });
      instanceTabs.resetForTests();
    };
    visit(a);
    instanceTabs.open(3101);
    visit(b);
    instanceTabs.open(3102);
    visit(a);
    expect(instanceTabs.getSnapshot()).toEqual({ openPorts: [3101], activePort: null, framedPorts: [] });
    visit(b);
    expect(instanceTabs.getSnapshot().openPorts).toEqual([3102]);
  });

  it("opens a tab once, brings it to the front and frames it", () => {
    const storage = memoryStorage();
    vi.stubGlobal("window", { sessionStorage: storage });

    instanceTabs.open(3206);
    instanceTabs.open(3210);
    instanceTabs.open(3206);

    expect(instanceTabs.getSnapshot()).toEqual({
      openPorts: [3206, 3210],
      activePort: 3206,
      framedPorts: [3210, 3206],
    });
    expect(storage.values.get(INSTANCE_TABS_STORAGE_KEY)).toBe("[3206,3210]");
  });

  it("returns to Home or this session without closing instance tabs", () => {
    vi.stubGlobal("window", { sessionStorage: memoryStorage() });
    instanceTabs.open(3206);
    instanceTabs.activate(null);
    expect(instanceTabs.getSnapshot()).toMatchObject({ openPorts: [3206], activePort: null });
    instanceTabs.activate(3299);
    expect(instanceTabs.getSnapshot().activePort).toBeNull();
  });

  it("closing a tab drops its frame and leaves the front tab otherwise alone", () => {
    vi.stubGlobal("window", { sessionStorage: memoryStorage() });
    instanceTabs.open(3206);
    instanceTabs.open(3210);
    instanceTabs.close(3206);
    expect(instanceTabs.getSnapshot()).toEqual({
      openPorts: [3210],
      activePort: 3210,
      framedPorts: [3210],
    });
    instanceTabs.close(3210);
    expect(instanceTabs.getSnapshot()).toEqual({ openPorts: [], activePort: null, framedPorts: [] });
  });

  it("restores open tabs without loading their frames, ignoring invalid entries", () => {
    vi.stubGlobal("window", {
      sessionStorage: memoryStorage({ [INSTANCE_TABS_STORAGE_KEY]: '[3206,"x",3206,0,70000,3210]' }),
    });
    expect(instanceTabs.getSnapshot()).toEqual({
      openPorts: [3206, 3210],
      activePort: null,
      framedPorts: [],
    });
  });

  it("keeps working when storage throws", () => {
    vi.stubGlobal("window", {
      sessionStorage: {
        getItem: () => {
          throw new Error("blocked");
        },
        setItem: () => {
          throw new Error("blocked");
        },
      },
    });
    instanceTabs.open(3206);
    expect(instanceTabs.getSnapshot().openPorts).toEqual([3206]);
  });

  it("keeps only the most recently used frames mounted", () => {
    vi.stubGlobal("window", { sessionStorage: memoryStorage() });
    for (const port of [3201, 3202, 3203, 3204]) instanceTabs.open(port);
    expect(instanceTabs.getSnapshot().framedPorts).toEqual([3202, 3203, 3204]);
    expect(MAX_MOUNTED_FRAMES).toBe(3);
    instanceTabs.activate(3202);
    expect(instanceTabs.getSnapshot().framedPorts).toEqual([3203, 3204, 3202]);
    instanceTabs.activate(3201);
    expect(instanceTabs.getSnapshot().framedPorts).toEqual([3204, 3202, 3201]);
    expect(instanceTabs.getSnapshot().openPorts).toEqual([3201, 3202, 3203, 3204]);
  });

  it("treats only a frame named by the tab host as embedded", () => {
    vi.stubGlobal("window", { name: INSTANCE_TAB_FRAME_NAME });
    expect(isEmbeddedInstanceTab()).toBe(true);
    vi.stubGlobal("window", { name: "ide-preview" });
    expect(isEmbeddedInstanceTab()).toBe(false);
  });

  it("notifies subscribers only on change", () => {
    vi.stubGlobal("window", { sessionStorage: memoryStorage() });
    const listener = vi.fn();
    instanceTabs.subscribe(listener);
    instanceTabs.open(3206);
    instanceTabs.activate(3206);
    expect(listener).toHaveBeenCalledTimes(1);
  });
});

describe("instanceOrigin", () => {
  afterEach(() => resetBridgedDesktopOriginForTests());

  it("keeps the page host name and protocol when unbridged", () => {
    expect(instanceOrigin(3210, { hostname: "127.0.0.1", protocol: "http:" })).toBe(
      "http://127.0.0.1:3210",
    );
    expect(instanceOrigin(3210, { hostname: "localhost", protocol: "https:" })).toBe(
      "https://localhost:3210",
    );
    expect(instanceOrigin(3210, { hostname: "[::1]", protocol: "http:" })).toBe("http://[::1]:3210");
    expect(instanceOrigin(3210, { hostname: "::1", protocol: "http:" })).toBe("http://[::1]:3210");
  });

  it("rewrites peer 127.0.0.1 instance origins to localhost when bridged on 127.0.0.1", () => {
    setBridgedDesktopOrigin("http://127.0.0.1:41234");
    expect(instanceOrigin(8082, { hostname: "127.0.0.1", protocol: "http:" })).toBe(
      "http://localhost:8082",
    );
    // Own bridge port remains on 127.0.0.1.
    expect(instanceOrigin(41234, { hostname: "127.0.0.1", protocol: "http:" })).toBe(
      "http://127.0.0.1:41234",
    );
    // Explicit override works independently of module state.
    expect(
      instanceOrigin(
        8082,
        { hostname: "127.0.0.1", protocol: "http:" },
        { bridgedDesktopOrigin: null },
      ),
    ).toBe("http://127.0.0.1:8082");
  });
});

describe("isPeerInstancePort", () => {
  afterEach(() => resetBridgedDesktopOriginForTests());

  it("keeps the parent origin out of the peer frames, including default ports and bridged 127.0.0.1 windows", () => {
    const secure = { hostname: "localhost", origin: "https://localhost", protocol: "https:" };
    const development = {
      hostname: "[::1]",
      origin: "http://[::1]:3299",
      protocol: "http:",
    };
    expect(isPeerInstancePort(443, secure)).toBe(false);
    expect(isPeerInstancePort(3299, development)).toBe(false);
    expect(isPeerInstancePort(3300, development)).toBe(true);

    setBridgedDesktopOrigin("http://127.0.0.1:41234");
    const bridged = {
      hostname: "127.0.0.1",
      origin: "http://127.0.0.1:41234",
      protocol: "http:",
    };
    expect(isPeerInstancePort(41234, bridged)).toBe(false);
    expect(isPeerInstancePort(8082, bridged)).toBe(true);
  });
});
