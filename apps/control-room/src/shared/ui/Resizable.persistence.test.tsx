import { act, useLayoutEffect, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";

type MockLayout = Record<string, number>;

const mockGroupState = vi.hoisted(() => ({
  currentLayout: {} as MockLayout,
  deferSecondPanelRegistration: false,
  lastSetLayout: null as MockLayout | null,
  onLayoutChanged: null as ((layout: MockLayout, meta: unknown) => void) | null,
  throwFirstSetLayoutCount: 0,
  setLayoutCalls: 0,
}));

vi.mock("react-resizable-panels", () => ({
  Group: ({
    children,
    groupRef,
    onLayoutChanged,
    orientation,
  }: {
    children?: ReactNode;
    groupRef?: {
      current: {
        getLayout: () => MockLayout;
        setLayout: (layout: MockLayout) => MockLayout;
      } | null;
    };
    onLayoutChanged?: (layout: MockLayout, meta: unknown) => void;
    orientation?: "horizontal" | "vertical";
  }) => {
    // Assign imperative handle and simulate v4 synchronous mount layout inside
    // useLayoutEffect (before parent useEffect) to satisfy react-hooks/refs.
    useLayoutEffect(() => {
      if (groupRef) {
        groupRef.current = {
          getLayout: () => mockGroupState.currentLayout,
          setLayout: (layout: MockLayout) => {
            mockGroupState.setLayoutCalls += 1;
            if (
              mockGroupState.setLayoutCalls <=
              mockGroupState.throwFirstSetLayoutCount
            ) {
              throw new Error("Panel not registered yet");
            }
            mockGroupState.lastSetLayout = layout;
            mockGroupState.currentLayout = layout;
            return layout;
          },
        };
      }
      mockGroupState.onLayoutChanged = onLayoutChanged ?? null;

      if (mockGroupState.deferSecondPanelRegistration) {
        mockGroupState.currentLayout = { "viewport-main:slot-0": 100 };
        onLayoutChanged?.({ "viewport-main:slot-0": 100 }, { source: "mount" });
      } else {
        const defaultTwoPanel = {
          "viewport-main:slot-0": 50,
          "viewport-main:slot-1": 50,
        };
        mockGroupState.currentLayout = defaultTwoPanel;
        onLayoutChanged?.(defaultTwoPanel, { source: "mount" });
      }
    }, [groupRef, onLayoutChanged, orientation]);

    return <div data-orientation={orientation}>{children}</div>;
  },
  Panel: ({ children, id }: { children?: ReactNode; id?: string }) => (
    <div data-panel="true" id={id}>
      {children}
    </div>
  ),
  Separator: () => <div role="separator" />,
}));

import { ResizablePanel, ResizablePanelGroup } from "./Resizable";

function createMemoryStorage(): Storage {
  const entries = new Map<string, string>();
  return {
    get length() {
      return entries.size;
    },
    clear() {
      entries.clear();
    },
    getItem(key: string) {
      return entries.get(key) ?? null;
    },
    key(index: number) {
      return Array.from(entries.keys())[index] ?? null;
    },
    removeItem(key: string) {
      entries.delete(key);
    },
    setItem(key: string, value: string) {
      entries.set(key, String(value));
    },
  };
}

beforeEach(() => {
  mockGroupState.currentLayout = {};
  mockGroupState.deferSecondPanelRegistration = false;
  mockGroupState.lastSetLayout = null;
  mockGroupState.onLayoutChanged = null;
  mockGroupState.throwFirstSetLayoutCount = 0;
  mockGroupState.setLayoutCalls = 0;
});

describe("ResizablePanelGroup persistence across Single -> Split transitions", () => {
  it("preserves stored split ratio across panelCount 1 -> 2 and persists subsequent drags", async () => {
    const dom = installSimulationPreparationTestDom();
    Object.defineProperty(window, "localStorage", {
      configurable: true,
      value: createMemoryStorage(),
      writable: true,
    });
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    const slotIds = ["viewport-main:slot-0", "viewport-main:slot-1"] as const;
    const savedBeside = {
      "viewport-main:slot-0": 35,
      "viewport-main:slot-1": 65,
    };
    const savedBelow = {
      "viewport-main:slot-0": 70,
      "viewport-main:slot-1": 30,
    };
    window.localStorage.setItem(
      "fullmag.viewport-main.split.beside",
      JSON.stringify(savedBeside),
    );
    window.localStorage.setItem(
      "fullmag.viewport-main.split.below",
      JSON.stringify(savedBelow),
    );

    try {
      // 1. Mount in Single mode (panelCount=1, no autoSaveId).
      await act(async () => {
        root.render(
          <ResizablePanelGroup
            direction="horizontal"
            panelCount={1}
            panelIds={["viewport-main:slot-0"]}
          >
            <ResizablePanel id="viewport-main:slot-0" minSize="25%">
              <div>Slot 0</div>
            </ResizablePanel>
          </ResizablePanelGroup>,
        );
      });

      // 2. Transition Single -> Split Right (panelCount=2): synchronous 50/50
      // mount callback must NOT clobber the stored 35/65 ratio.
      await act(async () => {
        root.render(
          <ResizablePanelGroup
            autoSaveId="fullmag.viewport-main.split.beside"
            direction="horizontal"
            panelCount={2}
            panelIds={slotIds}
          >
            <ResizablePanel id="viewport-main:slot-0" minSize="25%">
              <div>Slot 0</div>
            </ResizablePanel>
            <ResizablePanel
              defaultSize="50%"
              id="viewport-main:slot-1"
              minSize="25%"
            >
              <div>Slot 1</div>
            </ResizablePanel>
          </ResizablePanelGroup>,
        );
      });

      expect(mockGroupState.lastSetLayout).toEqual(savedBeside);
      expect(
        JSON.parse(
          window.localStorage.getItem("fullmag.viewport-main.split.beside") ??
            "{}",
        ),
      ).toEqual(savedBeside);

      // 3. Subsequent user drag after restore persists cleanly.
      const draggedBeside = {
        "viewport-main:slot-0": 42,
        "viewport-main:slot-1": 58,
      };
      await act(async () => {
        mockGroupState.onLayoutChanged?.(draggedBeside, { source: "drag" });
      });
      expect(
        JSON.parse(
          window.localStorage.getItem("fullmag.viewport-main.split.beside") ??
            "{}",
        ),
      ).toEqual(draggedBeside);

      // 4. Switching beside -> below preserves stored below ratio too.
      await act(async () => {
        root.render(
          <ResizablePanelGroup
            autoSaveId="fullmag.viewport-main.split.below"
            direction="vertical"
            panelCount={2}
            panelIds={slotIds}
          >
            <ResizablePanel id="viewport-main:slot-0" minSize="25%">
              <div>Slot 0</div>
            </ResizablePanel>
            <ResizablePanel
              defaultSize="50%"
              id="viewport-main:slot-1"
              minSize="25%"
            >
              <div>Slot 1</div>
            </ResizablePanel>
          </ResizablePanelGroup>,
        );
      });

      expect(mockGroupState.lastSetLayout).toEqual(savedBelow);
      expect(
        JSON.parse(
          window.localStorage.getItem("fullmag.viewport-main.split.below") ??
            "{}",
        ),
      ).toEqual(savedBelow);
    } finally {
      await act(async () => {
        root.unmount();
      });
      dom.restore();
    }
  });

  it("waits until all expected panels register and migrates legacy panel IDs without losing ratios", async () => {
    const dom = installSimulationPreparationTestDom();
    Object.defineProperty(window, "localStorage", {
      configurable: true,
      value: createMemoryStorage(),
      writable: true,
    });
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    const slotIds = ["viewport-main:slot-0", "viewport-main:slot-1"] as const;
    // Legacy saved split ratio from pre-slot per-module IDs.
    window.localStorage.setItem(
      "fullmag.viewport-main.split.beside",
      JSON.stringify({
        "viewport-main:analysis-plots": 36,
        "viewport-main:viewport-3d": 64,
      }),
    );

    mockGroupState.deferSecondPanelRegistration = true;

    try {
      await act(async () => {
        root.render(
          <ResizablePanelGroup
            autoSaveId="fullmag.viewport-main.split.beside"
            direction="horizontal"
            panelCount={2}
            panelIds={slotIds}
          >
            <ResizablePanel id="viewport-main:slot-0" minSize="25%">
              <div>Slot 0</div>
            </ResizablePanel>
            <ResizablePanel
              defaultSize="50%"
              id="viewport-main:slot-1"
              minSize="25%"
            >
              <div>Slot 1</div>
            </ResizablePanel>
          </ResizablePanelGroup>,
        );
      });

      // Second panel hasn't registered yet: setLayout wasn't called and storage wasn't wiped.
      expect(mockGroupState.setLayoutCalls).toBe(0);
      expect(
        JSON.parse(
          window.localStorage.getItem("fullmag.viewport-main.split.beside") ??
            "{}",
        ),
      ).toEqual({
        "viewport-main:analysis-plots": 36,
        "viewport-main:viewport-3d": 64,
      });

      // Once panel 2 registers and emits its initial 50/50 callback, the
      // legacy ratio migrates cleanly onto slot-0 / slot-1 and is restored.
      await act(async () => {
        mockGroupState.onLayoutChanged?.(
          { "viewport-main:slot-0": 50, "viewport-main:slot-1": 50 },
          { source: "mount" },
        );
      });
      expect(mockGroupState.setLayoutCalls).toBe(1);
      expect(mockGroupState.lastSetLayout).toEqual({
        "viewport-main:slot-0": 36,
        "viewport-main:slot-1": 64,
      });
      expect(
        JSON.parse(
          window.localStorage.getItem("fullmag.viewport-main.split.beside") ??
            "{}",
        ),
      ).toEqual({
        "viewport-main:slot-0": 36,
        "viewport-main:slot-1": 64,
      });
    } finally {
      await act(async () => {
        root.unmount();
      });
      dom.restore();
    }
  });

  it("recovers from a transient setLayout error during mount without deleting localStorage", async () => {
    const dom = installSimulationPreparationTestDom();
    Object.defineProperty(window, "localStorage", {
      configurable: true,
      value: createMemoryStorage(),
      writable: true,
    });
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    const slotIds = ["viewport-main:slot-0", "viewport-main:slot-1"] as const;
    window.localStorage.setItem(
      "fullmag.viewport-main.split.beside",
      JSON.stringify({
        "viewport-main:primary": 32,
        "viewport-main:companion": 68,
      }),
    );

    // Throw on both initial child useLayoutEffect callback AND parent useEffect,
    // then succeed on the settled layout callback after panels finish mounting.
    mockGroupState.throwFirstSetLayoutCount = 2;

    try {
      await act(async () => {
        root.render(
          <ResizablePanelGroup
            autoSaveId="fullmag.viewport-main.split.beside"
            direction="horizontal"
            panelCount={2}
            panelIds={slotIds}
          >
            <ResizablePanel id="viewport-main:slot-0" minSize="25%">
              <div>Slot 0</div>
            </ResizablePanel>
            <ResizablePanel
              defaultSize="50%"
              id="viewport-main:slot-1"
              minSize="25%"
            >
              <div>Slot 1</div>
            </ResizablePanel>
          </ResizablePanelGroup>,
        );
      });

      // Both transient mount setLayout attempts threw: storage MUST remain intact.
      expect(mockGroupState.setLayoutCalls).toBe(2);
      expect(
        JSON.parse(
          window.localStorage.getItem("fullmag.viewport-main.split.beside") ??
            "{}",
        ),
      ).toEqual({
        "viewport-main:primary": 32,
        "viewport-main:companion": 68,
      });

      // Next layout notification after panels settle retries and succeeds!
      await act(async () => {
        mockGroupState.onLayoutChanged?.(
          { "viewport-main:slot-0": 50, "viewport-main:slot-1": 50 },
          { source: "mount" },
        );
      });
      expect(mockGroupState.setLayoutCalls).toBe(3);
      expect(mockGroupState.lastSetLayout).toEqual({
        "viewport-main:slot-0": 32,
        "viewport-main:slot-1": 68,
      });
      expect(
        JSON.parse(
          window.localStorage.getItem("fullmag.viewport-main.split.beside") ??
            "{}",
        ),
      ).toEqual({
        "viewport-main:slot-0": 32,
        "viewport-main:slot-1": 68,
      });
    } finally {
      await act(async () => {
        root.unmount();
      });
      dom.restore();
    }
  });
});
