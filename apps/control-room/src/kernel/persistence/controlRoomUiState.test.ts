import { describe, expect, it } from "vitest";

import { EventBus } from "../events/EventBus";
import type { KernelEventMap } from "../events/eventTypes";
import { LayoutController } from "../layout/LayoutController";
import { DEFAULT_LAYOUT, type LayoutState } from "../layout/layoutTypes";

import {
  applyControlRoomUiState,
  exportControlRoomUiState,
  layoutStateToJson,
  readLayoutState,
} from "./controlRoomUiState";

function baseLayoutRecord(
  overrides: Record<string, unknown> = {},
): Record<string, unknown> {
  return {
    activeBottomPanelTab: "telemetry",
    activeModuleTab: "home",
    activeViewportMainModuleId: "viewport-3d",
    focusedSlot: null,
    panelVisible: { bottom: true, left: true, right: true },
    ...overrides,
  };
}

describe("controlRoomUiState", () => {
  it("readLayoutState round-trips viewportCompanion including placement and reversed", () => {
    const splitState: LayoutState = {
      ...DEFAULT_LAYOUT,
      activeViewportMainModuleId: "viewport-3d",
      viewportCompanion: {
        moduleId: "live-charts",
        placement: "below",
        reversed: true,
      },
    };

    const json = layoutStateToJson(splitState);
    expect(json.viewportCompanion).toEqual({
      moduleId: "live-charts",
      placement: "below",
      reversed: true,
    });

    const restored = readLayoutState(json);
    expect(restored).not.toBeNull();
    expect(restored?.viewportCompanion).toEqual({
      moduleId: "live-charts",
      placement: "below",
      reversed: true,
    });

    // Non-reversed companion round-trips cleanly across beside placement and script-editor.
    const besideState: LayoutState = {
      ...DEFAULT_LAYOUT,
      activeViewportMainModuleId: "field-map",
      viewportCompanion: {
        moduleId: "script-editor",
        placement: "beside",
        reversed: false,
      },
    };
    const besideJson = layoutStateToJson(besideState);
    expect(besideJson.viewportCompanion).toEqual({
      moduleId: "script-editor",
      placement: "beside",
    });
    expect(readLayoutState(besideJson)?.viewportCompanion).toEqual({
      moduleId: "script-editor",
      placement: "beside",
    });
  });

  it("readLayoutState drops self-paired or malformed viewportCompanion cleanly", () => {
    const cases: Array<Record<string, unknown>> = [
      // Self-paired: companion matches activeViewportMainModuleId.
      baseLayoutRecord({
        activeViewportMainModuleId: "viewport-3d",
        viewportCompanion: { moduleId: "viewport-3d", placement: "beside" },
      }),
      // Padded-whitespace self-paired: active module trims to same ID as companion.
      baseLayoutRecord({
        activeViewportMainModuleId: " viewport-3d ",
        viewportCompanion: { moduleId: "viewport-3d", placement: "beside" },
      }),
      // Unknown module ID.
      baseLayoutRecord({
        viewportCompanion: { moduleId: "nonexistent-tab", placement: "beside" },
      }),
      // Blank module ID.
      baseLayoutRecord({
        viewportCompanion: { moduleId: "   ", placement: "beside" },
      }),
      // Invalid placement value.
      baseLayoutRecord({
        viewportCompanion: { moduleId: "analysis-plots", placement: "left" },
      }),
      // Missing placement.
      baseLayoutRecord({
        viewportCompanion: { moduleId: "analysis-plots" },
      }),
      // Non-boolean reversed.
      baseLayoutRecord({
        viewportCompanion: {
          moduleId: "analysis-plots",
          placement: "beside",
          reversed: "yes",
        },
      }),
      // Analyze Studio owns its own internal split and cannot be a Live split companion (Call A).
      baseLayoutRecord({
        activeViewportMainModuleId: "viewport-3d",
        viewportCompanion: { moduleId: "analysis-plots", placement: "below", reversed: true },
      }),
      // Malformed non-object companion payload.
      baseLayoutRecord({
        viewportCompanion: ["live-charts", "beside"],
      }),
      baseLayoutRecord({
        viewportCompanion: "live-charts",
      }),
    ];

    for (const record of cases) {
      const restored = readLayoutState(record as never);
      expect(restored).not.toBeNull();
      expect(restored?.activeViewportMainModuleId).toBe("viewport-3d");
      expect(restored?.viewportCompanion).toBeNull();
    }

    // Active Analyze primary also drops any persisted Live companion cleanly.
    const analyzePrimaryRestored = readLayoutState(
      baseLayoutRecord({
        activeViewportMainModuleId: "analysis-plots",
        viewportCompanion: { moduleId: "script-editor", placement: "beside" },
      }) as never,
    );
    expect(analyzePrimaryRestored?.activeViewportMainModuleId).toBe("analysis-plots");
    expect(analyzePrimaryRestored?.viewportCompanion).toBeNull();
  });

  it("omits viewportCompanion from serialized default layout for backward compatibility", () => {
    const bus = new EventBus<KernelEventMap>();
    const layout = new LayoutController(bus);
    const exported = exportControlRoomUiState({ layout });
    expect(exported.kernel_layout).toEqual({
      activeBottomPanelTab: "telemetry",
      activeModuleTab: "home",
      activeViewportMainModuleId: "viewport-3d",
      focusedSlot: null,
      panelVisible: { bottom: true, left: true, right: true },
    });
  });

  it("round-trips split layout through exportControlRoomUiState and applyControlRoomUiState", () => {
    const bus = new EventBus<KernelEventMap>();
    const sourceLayout = new LayoutController(bus);
    sourceLayout.openCenterSplit("below", "live-charts");
    sourceLayout.swapViewportSplit();

    const snapshot = exportControlRoomUiState({ layout: sourceLayout });

    const targetLayout = new LayoutController(new EventBus<KernelEventMap>());
    applyControlRoomUiState({ layout: targetLayout }, snapshot);

    expect(targetLayout.get().activeViewportMainModuleId).toBe("viewport-3d");
    expect(targetLayout.get().viewportCompanion).toEqual({
      moduleId: "live-charts",
      placement: "below",
      reversed: true,
    });
  });
});
