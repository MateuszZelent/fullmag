import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  installSimulationPreparationTestDom,
  type TestElement,
} from "../../../kernel/layout/simulationPreparationTestDom.test-support";
import { parseDesktopUpdate, type DesktopUpdate } from "../model/desktopUpdates";
import { DesktopUpdates, UpdateDetails } from "./DesktopUpdates";

const release = {
  installed: "v0.1.0-cuda.01234567.20261217",
  platform: "windows-x86_64",
  solver_profile: "native-mpi",
  automatic: true,
  status: "available",
  version: "v0.1.1",
} as const;

describe("desktop update reports", () => {
  it("only accepts compatible, well-formed reports from the host", () => {
    expect(parseDesktopUpdate(release)).toEqual(release);
    for (const raw of [
      null, {}, { ...release, status: "unknown" }, { ...release, automatic: 0 },
      { ...release, solver_profile: "native-check" }, { ...release, platform: "other" },
      { ...release, version: null }, { ...release, version: "https://example.org/" },
      { ...release, version: "v1.2.3." }, { ...release, version: "v1.2.3-alpha_1" },
      { ...release, version: "v1.2.3..zip" },
    ]) expect(parseDesktopUpdate(raw)).toBeNull();
  });

  it("renders the installed tag and matching platform without a direct download URL", () => {
    const details = (report: DesktopUpdate) => renderToStaticMarkup(
      <UpdateDetails report={report} pending={null} message={null} request={vi.fn()} />,
    );
    const html = details(release);
    expect(html).toContain(release.installed);
    expect(html).toContain("CUDA + MPI");
    expect(html).toContain("Download for Windows");
    expect(html).not.toContain("href=");
    expect(details({ ...release, platform: "linux-x86_64" })).toContain("Download for Linux");
    const offline = details({ ...release, status: "unavailable" });
    expect(offline).toContain("Could not check GitHub Releases");
    expect(offline).not.toContain("Download for");
    expect(offline).not.toContain("No newer");
  });
});

describe("Home update controls", () => {
  let root: Root;
  let container: TestElement;
  let restore: () => void;
  const invoke = vi.fn();
  const mount = () => act(async () => root.render(<DesktopUpdates fallback={<span>Workspace notice</span>} />));

  beforeEach(() => {
    const dom = installSimulationPreparationTestDom();
    restore = dom.restore;
    container = dom.document.createElement("div");
    root = createRoot(container as unknown as HTMLDivElement);
    Object.assign(window, { top: window });
    invoke.mockReset().mockResolvedValue(release);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    restore();
  });

  it("preserves the workspace notice in browsers and when the command is unavailable", async () => {
    await mount();
    expect(container.textContent).toBe("Workspace notice");
    expect(invoke).not.toHaveBeenCalled();
    await act(async () => root.render(null));
    window.__TAURI__ = { core: { invoke } };
    invoke.mockRejectedValue(new Error("not allowed"));
    await mount();
    expect(container.textContent).toBe("Workspace notice");
    expect(invoke).toHaveBeenCalledOnce();
  });

  it("only requests the initial check and shows the available version without opening anything", async () => {
    window.__TAURI__ = { core: { invoke } };
    await mount();
    expect(invoke.mock.calls).toEqual([["desktop_updates", { request: { kind: "startup" } }]]);
    expect(container.textContent).toContain(release.version);
    expect(container.textContent).not.toContain("Workspace notice");
  });

  it("only asks to open the confirmed version after the user activates Download", async () => {
    const request = vi.fn();
    await act(async () => root.render(
      <UpdateDetails report={release} pending={null} message={null} request={request} />,
    ));
    const download = container.querySelectorAll("button").find((button) => button.textContent.includes("Download"));
    expect(request).not.toHaveBeenCalled();
    await act(async () => download!.click());
    expect(request.mock.calls).toEqual([[{ kind: "download", version: release.version }]]);
  });
});
