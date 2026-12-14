import { afterEach, describe, expect, it, vi } from "vitest";

import type { ControlRoomApi } from "@/kernel/api/ControlRoomApi";
import type { ResourceInvalidationController } from "@/kernel/resources/ResourceInvalidationController";
import { executeSaveScript } from "./scriptAuthoringBridgeActions";
import { scriptEditorStore } from "./scriptEditorStore";

vi.mock("@/modules/start/public", () => ({
  saveAndBindScript: vi.fn(async () => {
    throw new Error("Tauri saveAndBindScript must never be called in remote mode");
  }),
}));

describe("executeSaveScript remote host_dialog_required flow", () => {
  afterEach(() => {
    scriptEditorStore.resetForSessionChange(null, { resetPreferences: true });
    vi.clearAllMocks();
  });

  it("opens ServerFileBrowser save-file and calls api.model.saveScriptAs when !canUseLocalDesktopFs", async () => {
    scriptEditorStore.hydrateFromServer({
      sessionId: "s-remote-1",
      script_path: "/scratch/pcss/untitled.py",
      source: "import fullmag as fm\n",
      origin: "canonical",
      managed_copy_path: null,
      canonical: true,
      script_revision: 1,
      scene_revision: 1,
      live_scene_revision: 1,
      script_binding_id: "bind-1",
      binding_revision: 1,
      source_sha256: "a".repeat(64),
      disk_sha256: null,
      disk_source: null,
      disk_write_policy: "host_dialog_required",
      unsaved_to_disk: true,
      disk_drift: false,
      bindings: [],
      unpatched_scene_drift: false,
    });

    const saveScriptAs = vi.fn(async () => ({
      saved_path: "/scratch/pcss/scripts/yig_waveguide.py",
      bytes_written: 32,
      disk_sha256: "b".repeat(64),
      script_binding_id: "bind-2",
      binding_revision: 2,
      script_revision: 2,
      bound: true,
      disk_write_policy: "direct" as const,
      workspace_item_id: "wi-script-99",
    }));
    const getScript = vi.fn(async () => ({
      script_path: "/scratch/pcss/scripts/yig_waveguide.py",
      source: "import fullmag as fm\n# updated\n",
      origin: "user",
      canonical: false,
      script_revision: 2,
      scene_revision: 1,
      script_binding_id: "bind-2",
      binding_revision: 2,
      source_sha256: "b".repeat(64),
      disk_sha256: "b".repeat(64),
      disk_write_policy: "direct",
      unsaved_to_disk: false,
      disk_drift: false,
      bindings: [],
      unpatched_scene_drift: false,
    }));
    const requestServerFileBrowser = vi.fn(async () => ({
      path: "/scratch/pcss/scripts/yig_waveguide.py",
      name: "yig_waveguide.py",
      kind: "new_file" as const,
      overwrite: true,
    }));

    const invalidate = vi.fn();
    const consentedExactKeys = new Set<string>(["old-exact"]);
    const consentedBindingKeys = new Set<string>(["old-binding"]);

    const result = await executeSaveScript(
      {
        source: "import fullmag as fm\n# updated\n",
        target: "session_script",
      },
      {
        api: {
          model: { saveScriptAs, getScript },
        } as unknown as ControlRoomApi,
        resources: { invalidate } as unknown as ResourceInvalidationController,
        sessionId: "s-remote-1",
        sessionScopeKey: "scope-remote-1",
        authoringPin: null,
        liveScene: null,
        canUseLocalDesktopFs: false,
        hasServerFileBrowserHost: () => true,
        requestServerFileBrowser,
        consentedExactKeys,
        consentedBindingKeys,
        refetchScript: vi.fn(),
        isCurrentSessionScope: () => true,
      },
    );

    expect(result).toEqual({
      status: "completed",
      message: "Saved and bound /scratch/pcss/scripts/yig_waveguide.py.",
    });
    expect(requestServerFileBrowser).toHaveBeenCalledWith(
      expect.objectContaining({
        mode: "save-file",
        defaultExtension: ".py",
        extensions: [".py"],
      }),
    );
    expect(saveScriptAs).toHaveBeenCalledWith(
      {
        bind_session: true,
        overwrite: true,
        source: "import fullmag as fm\n# updated\n",
        target_path: "/scratch/pcss/scripts/yig_waveguide.py",
      },
      { sessionScopeKey: "scope-remote-1" },
    );
    expect(consentedExactKeys.size).toBe(0);
    expect(consentedBindingKeys.size).toBe(0);
    expect(scriptEditorStore.getSnapshot().scriptPath).toBe(
      "/scratch/pcss/scripts/yig_waveguide.py",
    );
    expect(scriptEditorStore.getSnapshot().diskWritePolicy).toBe("direct");
  });
});
