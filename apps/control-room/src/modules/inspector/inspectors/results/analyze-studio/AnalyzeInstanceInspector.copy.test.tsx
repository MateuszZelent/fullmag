// @vitest-environment jsdom
import { execFileSync } from "node:child_process";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import { createAnalyzeWorkspaceStore } from "@/kernel/analysis";
import { toastStore } from "@/shared/ui/toastStore";

import { AnalyzeInstanceInspector } from "./AnalyzeInstanceInspectorSpec";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  vi.unstubAllGlobals();
  toastStore.dismissAll();
});

async function copyConfiguration(writeText: (text: string) => Promise<void>) {
  const workspace = createAnalyzeWorkspaceStore();
  const instance = workspace.createDraftInstance({
    moduleId: "analysis.space-time-fft",
    label: "Layer µ\nunwanted = 42",
    targetScope: { kind: "spatial_roi", roiBox: [1, 2, 0, 8] },
    draftParams: {
      persistToResults: false,
      nested: [true, null, 'true "false" null', "C:\\runs\\m.zarr"],
      zeroPadFactor: 2,
    },
  });
  const element = document.createElement("div");
  document.body.appendChild(element);
  const root = createRoot(element);
  try {
    await act(async () => root.render(
      <AnalyzeInstanceInspector instance={instance} state={workspace.get()} workspace={workspace} />,
    ));
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    const button = Array.from(element.querySelectorAll("button")).find((b) => b.textContent === "Copy Python");
    expect(button).toBeDefined();
    await act(async () => button!.click());
    return instance;
  } finally {
    await act(async () => root.unmount());
    element.remove();
  }
}

describe("Analyze instance configuration export", () => {
  it("runs in Python with a missing source and preserves literal text in nested settings", async () => {
    const write = vi.fn<(text: string) => Promise<void>>().mockResolvedValue(undefined);
    const instance = await copyConfiguration(write);
    expect(write).toHaveBeenCalledOnce();
    const script = write.mock.calls[0]![0];
    const output = execFileSync("python3", ["-I", "-B", "-"], {
      encoding: "utf8",
      input: [
        script,
        "import json",
        "assert 'unwanted' not in globals()",
        "print(json.dumps([label, module_id, source_id, source_revision, input_bindings, target_scope, params]))",
      ].join("\n"),
    });
    expect(JSON.parse(output)).toEqual([
      instance.label, instance.moduleId, null, null, instance.inputBindings, instance.targetScope, instance.draftParams,
    ]);
  });

  it("reports a clipboard rejection without showing a success toast", async () => {
    const notify = vi.spyOn(toastStore, "notify");
    try {
      await copyConfiguration(async () => { throw new Error("Permission denied"); });
      expect(notify).toHaveBeenCalledTimes(1);
      expect(notify).toHaveBeenCalledWith(expect.objectContaining({ variant: "error" }));
    } finally {
      notify.mockRestore();
    }
  });
});
