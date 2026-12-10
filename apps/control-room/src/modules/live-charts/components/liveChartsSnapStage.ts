import type { LiveChartWindowId } from "../liveChartsUiStore";
import type { LiveChartSnapGeometry } from "./liveChartsSnapLayout";

export function findLiveChartSnapStage(anchor: HTMLElement | null): HTMLElement | null {
  const workspace = anchor?.closest(".fm-workspace-body");
  if (!workspace) return null;
  const stages = Array.from(workspace.querySelectorAll<HTMLElement>(".fm-lc-stage[data-snap-windows]"))
    .filter((stage) => stage.closest(".fm-workspace-body") === workspace && !stage.closest("[hidden], [inert]"));
  return stages.length === 1 ? stages[0]! : null;
}

export function readLiveChartSnapGeometry(stage: HTMLElement | null): LiveChartSnapGeometry | null {
  const windows = stage?.getAttribute("data-snap-windows");
  if (!stage || !windows) return null;
  return {
    availableWindows: JSON.parse(windows) as LiveChartWindowId[],
    stacked: stage.ownerDocument.defaultView?.getComputedStyle(stage)
      .getPropertyValue("--fm-lc-stacked-tiles").trim() === "1",
  };
}
