// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { ExecutionProfile } from "@/kernel/api/apiTypes";

const { resource } = vi.hoisted(() => {
  const profile: ExecutionProfile = {
    schema_version: "execution_profile.v1",
    profile_id: "exec:interactive",
    version: "2",
    description: "Interactive GPU profile",
    defaults: {
      backend: "fdm",
      device: "gpu",
      precision: "double",
      mode: "strict",
      resources: {
        target: { kind: "local" },
        cpu: { threads: 4, affinity: "compact" },
        gpu: {
          selector: "allow_list",
          device_uuids: ["GPU-0123456789abcdef"],
          devices_per_task: 1,
          vram_per_device_bytes: 8 * 1024 ** 3,
        },
        ram: { reservation_bytes: 16 * 1024 ** 3 },
        scratch: { reservation_bytes: 2 * 1024 ** 3 },
        parallelism: { kind: "single_process" },
        placement: "balanced",
      },
    },
  };

  return {
    resource: {
      data: {
        schema_version: "execution_profile_catalog.v1",
        revision: 3,
        total: 1,
        offset: 0,
        next_offset: null,
        entries: [{
          profile,
          profile_sha256: "a".repeat(64),
          client_intent_id: "intent-profile-1",
          published_at: "2026-10-13T12:00:00.000Z",
          revision: 2,
        }],
      },
      status: "ready",
      error: null,
      refreshError: null,
      refetch: vi.fn(),
      findPublication: vi.fn(),
      scope: "test-resource-scope",
    },
  };
});

vi.mock("@/kernel/resources/useExecutionProfilesResource", () => ({
  useExecutionProfilesResource: () => resource,
}));

import { ExecutionProfilesSettings } from "./ExecutionProfilesSettings";
import { newExecutionProfileDraft, suggestedProfileVersion } from "./ExecutionProfilesSettings.model";
import {
  EXECUTION_BACKENDS,
  unavailableExecutionAvailability,
  type ExecutionAvailability,
} from "../model/executionAvailability";

const cpuOnlyAvailability: ExecutionAvailability = {
  byBackend: Object.fromEntries(
    EXECUTION_BACKENDS.map((backend) => [backend, {
      cpu: { enabled: true, reason: "" },
      gpu: unavailableExecutionAvailability.byBackend[backend].gpu,
    }]),
  ) as ExecutionAvailability["byBackend"],
};

describe("execution profile settings", () => {
  it("defaults a new profile to CPU without rewriting an existing GPU intent", () => {
    const newDraft = newExecutionProfileDraft(undefined, cpuOnlyAvailability);
    const existingGpuDraft = newExecutionProfileDraft(
      resource.data.entries[0].profile,
      cpuOnlyAvailability,
    );

    expect(newDraft.profile.defaults.device).toBe("cpu");
    expect(existingGpuDraft.profile.defaults.device).toBe("gpu");
  });

  it("suggests the next fixed number within one profile and leaves named versions to the operator", () => {
    const source = resource.data.entries[0]!.profile;
    const profiles = [source, { ...source, version: "9" }, { ...source, profile_id: "exec:other", version: "21" }];
    expect(suggestedProfileVersion(source, profiles)).toBe("10");
    expect(suggestedProfileVersion({ ...source, version: "2026.1" }, profiles)).toBe("");
  });

  it("inspects profile defaults while keeping publication actions read-only without the local operator", () => {
    const html = renderToStaticMarkup(<ExecutionProfilesSettings />);

    expect(html).toContain("<summary>Inspect</summary>");
    expect(html).toContain("CPU threads/task");
    expect(html).toContain("GPU-0123456789abcdef");
    expect(html).toContain("8 GiB");
    expect(html).toContain("16 GiB");
    expect(html).toContain("Publishing profiles is available only in the local Fullmag desktop app.");
    expect(html).toContain("Duplicate");
    expect(html).toContain("New version");
    expect(html).toContain("disabled");
  });

  it("enables publication actions only when a local operator callback is provided", () => {
    const html = renderToStaticMarkup(
      <ExecutionProfilesSettings
        canPublishExecutionProfiles
        onPublishExecutionProfile={() => Promise.resolve({} as never)}
      />,
    );

    expect(html).not.toContain("Publishing profiles is available only in the local Fullmag desktop app.");
    expect(html).toContain("Duplicate");
    expect(html).toContain("New version");
  });
});

it("keeps a new version draft when closing the editor without publishing", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const publish = vi.fn();
  const click = async (label: string) => {
    const button = Array.from(document.querySelectorAll<HTMLButtonElement>("button"))
      .find((entry) => entry.textContent?.trim() === label);
    if (!button) throw new Error(`Missing action ${label}`);
    await act(async () => button.click());
  };
  try {
    await act(async () => root.render(
      <ExecutionProfilesSettings canPublishExecutionProfiles onPublishExecutionProfile={publish} />,
    ));
    await click("New version");
    const version = () => document.querySelector<HTMLInputElement>('[role="dialog"] input[name="version"]')!;
    expect(version().value).toBe("3");
    expect(document.querySelector<HTMLInputElement>('[role="dialog"] input[name="profile"]')?.readOnly).toBe(true);
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
    await act(async () => {
      setter?.call(version(), "4");
      version().dispatchEvent(new Event("input", { bubbles: true }));
    });
    await click("Keep draft");
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    await click("Resume draft");
    expect(version().value).toBe("4");
    await click("Cancel");
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(publish).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});
