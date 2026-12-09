import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import { RunProgressView } from "./RunProgressPanel";
import type { RunProgressModel } from "./runProgressModel";

const activityHeavyModel: RunProgressModel = {
  activity: [
    { detail: "w1", id: "a1", label: "Warn 1", meta: null, timestampMs: 1, tone: "warning" },
    { detail: "w2", id: "a2", label: "Warn 2", meta: null, timestampMs: 2, tone: "warning" },
    { detail: "w3", id: "a3", label: "Warn 3", meta: null, timestampMs: 3, tone: "warning" },
    { detail: "e1", id: "a4", label: "Err 1", meta: null, timestampMs: 4, tone: "danger" },
    { detail: "e2", id: "a5", label: "Err 2", meta: null, timestampMs: 5, tone: "danger" },
  ],
  completedStages: 0,
  endedAtMs: null,
  failure: null,
  focus: "Relax",
  gaps: [],
  headline: "Running",
  overallPercent: 20,
  phase: "running",
  runId: "run-1",
  startedAtMs: 1,
  steps: [],
  totalStages: 1,
};

describe("Operations bar Problems pill count alignment (Bug #9a)", () => {
  it("uses canonical problemCount instead of activity log warning/danger count when provided", () => {
    const html = renderToStaticMarkup(
      <RunProgressView
        model={activityHeavyModel}
        onOpenProblems={vi.fn()}
        problemCount={1}
      />,
    );

    expect(html).toContain("fm-run-progress__problems-jump");
    expect(html).toContain('<span class="fm-run-progress__problems-count">1</span>');
    expect(html).not.toContain('<span class="fm-run-progress__problems-count">5</span>');
  });

  it("hides the Problems pill when canonical problemCount is 0 and no failure/mesh error is active", () => {
    const html = renderToStaticMarkup(
      <RunProgressView
        model={activityHeavyModel}
        onOpenProblems={vi.fn()}
        problemCount={0}
      />,
    );

    expect(html).not.toContain("fm-run-progress__problems-jump");
  });

  it("falls back to activity attentionCount when problemCount prop is omitted", () => {
    const html = renderToStaticMarkup(
      <RunProgressView
        model={activityHeavyModel}
        onOpenProblems={vi.fn()}
      />,
    );

    expect(html).toContain('<span class="fm-run-progress__problems-count">5</span>');
  });
});
