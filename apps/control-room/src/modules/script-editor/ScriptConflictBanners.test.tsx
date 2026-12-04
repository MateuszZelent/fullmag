// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";

import {
  buildR3BindingRevisionKey,
  buildR3SessionConsentKey,
  describeDiskWritePolicy,
  ScriptDiskConflictBanner,
  ScriptDiskWritePolicyBanner,
  ScriptExecuteConsentDialog,
  ScriptRunLockedBanner,
  ScriptUnpatchedComputeDialog,
  ScriptUnpatchedDriftBanner,
  shouldPromptForScriptExecuteConsent,
  type R3ScriptConsentTuple,
} from "./ScriptConflictBanners";
import type { DiskWritePolicy } from "./scriptEditorStore";

vi.mock("@radix-ui/react-dialog", () => ({
  Root: ({ open, children }: { open?: boolean; children?: ReactNode }) =>
    open ? <div data-slot="mock-dialog-root">{children}</div> : null,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Overlay: () => <div data-slot="mock-dialog-overlay" />,
  Content: ({ children, ...rest }: { children?: ReactNode } & Record<string, unknown>) => (
    <div {...rest}>{children}</div>
  ),
  Title: ({ children }: { children?: ReactNode }) => <h2>{children}</h2>,
  Description: ({ children }: { children?: ReactNode }) => <p>{children}</p>,
  Close: ({ children }: { children?: ReactNode }) => <>{children}</>,
}));

vi.mock("@radix-ui/react-tooltip", () => ({
  Provider: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Root: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Content: ({ children }: { children?: ReactNode }) => (
    <span data-slot="mock-tooltip-content">{children}</span>
  ),
}));

const activeRoots: Array<{ root: Root; host: HTMLDivElement }> = [];

function mountElement(element: ReactNode) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(element);
  });
  activeRoots.push({ root, host });
  return host;
}

beforeAll(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
});

afterEach(() => {
  while (activeRoots.length > 0) {
    const entry = activeRoots.pop()!;
    act(() => {
      entry.root.unmount();
    });
    entry.host.remove();
  }
});

describe("ScriptConflictBanners & R3 Execute Consent (ADR 0091)", () => {
  it("enforces R3 consent on (script_binding_id, binding_revision, script_sha256, session_scope)", () => {
    const baseTuple: R3ScriptConsentTuple = {
      sessionScope: "sess-1:scope-a",
      scriptBindingId: "bind-file-A",
      bindingRevision: 1,
      scriptSha256: "a".repeat(64),
    };
    const emptySet = new Set<string>();

    // 1. First execution of external user_file MUST prompt
    expect(
      shouldPromptForScriptExecuteConsent({
        tuple: baseTuple,
        origin: "user_file",
        diskConflict: false,
        consentedExactKeys: emptySet,
        consentedBindingKeys: emptySet,
        isUserInSessionEdit: false,
      }),
    ).toBe(true);

    const consentedExact = new Set([buildR3SessionConsentKey(baseTuple)]);
    const consentedBinding = new Set([buildR3BindingRevisionKey(baseTuple)]);

    // 2. Exact consented tuple does not re-prompt
    expect(
      shouldPromptForScriptExecuteConsent({
        tuple: baseTuple,
        origin: "user_file",
        diskConflict: false,
        consentedExactKeys: consentedExact,
        consentedBindingKeys: consentedBinding,
        isUserInSessionEdit: false,
      }),
    ).toBe(false);

    // 3. User's own in-session edit on SAME binding + revision does NOT re-prompt
    expect(
      shouldPromptForScriptExecuteConsent({
        tuple: { ...baseTuple, scriptSha256: "b".repeat(64) },
        origin: "user_file",
        diskConflict: false,
        consentedExactKeys: consentedExact,
        consentedBindingKeys: consentedBinding,
        isUserInSessionEdit: true,
      }),
    ).toBe(false);

    // 4. External disk hash change (NOT user edit) MUST re-prompt
    expect(
      shouldPromptForScriptExecuteConsent({
        tuple: { ...baseTuple, scriptSha256: "b".repeat(64) },
        origin: "user_file",
        diskConflict: false,
        consentedExactKeys: consentedExact,
        consentedBindingKeys: consentedBinding,
        isUserInSessionEdit: false,
      }),
    ).toBe(true);

    // 5. After DISK_CONFLICT MUST ALWAYS re-prompt even for same hash
    expect(
      shouldPromptForScriptExecuteConsent({
        tuple: baseTuple,
        origin: "user_file",
        diskConflict: true,
        consentedExactKeys: consentedExact,
        consentedBindingKeys: consentedBinding,
        isUserInSessionEdit: true,
      }),
    ).toBe(true);

    // 6. Different file (scriptBindingId) with IDENTICAL sha256 bytes MUST prompt!
    expect(
      shouldPromptForScriptExecuteConsent({
        tuple: { ...baseTuple, scriptBindingId: "bind-file-B" },
        origin: "user_file",
        diskConflict: false,
        consentedExactKeys: consentedExact,
        consentedBindingKeys: consentedBinding,
        isUserInSessionEdit: true,
      }),
    ).toBe(true);

    // 7. Re-bound file inside same session (bindingRevision bumped) MUST prompt!
    expect(
      shouldPromptForScriptExecuteConsent({
        tuple: { ...baseTuple, bindingRevision: 2 },
        origin: "user_file",
        diskConflict: false,
        consentedExactKeys: consentedExact,
        consentedBindingKeys: consentedBinding,
        isUserInSessionEdit: true,
      }),
    ).toBe(true);

    // 8. Different sessionScope MUST prompt!
    expect(
      shouldPromptForScriptExecuteConsent({
        tuple: { ...baseTuple, sessionScope: "sess-2:scope-b" },
        origin: "user_file",
        diskConflict: false,
        consentedExactKeys: consentedExact,
        consentedBindingKeys: consentedBinding,
        isUserInSessionEdit: true,
      }),
    ).toBe(true);

    // 9. Unconsented project (.fms) script MUST prompt even after a 1-char edit before first consent
    expect(
      shouldPromptForScriptExecuteConsent({
        tuple: { ...baseTuple, scriptBindingId: "bind-project-fms" },
        origin: "project",
        diskConflict: false,
        consentedExactKeys: emptySet,
        consentedBindingKeys: emptySet,
        isUserInSessionEdit: true,
      }),
    ).toBe(true);

    // 10. Generated/scratch session scripts stay frictionless on user in-session edits
    expect(
      shouldPromptForScriptExecuteConsent({
        tuple: { ...baseTuple, scriptBindingId: "bind-generated" },
        origin: "generated",
        diskConflict: false,
        consentedExactKeys: emptySet,
        consentedBindingKeys: emptySet,
        isUserInSessionEdit: true,
      }),
    ).toBe(false);
  });

  it("renders DISK_CONFLICT banner with Compare Diff, Reload from Disk, and Keep Buffer", () => {
    const onCompareDiff = vi.fn();
    const onReloadFromDisk = vi.fn();
    const onKeepBuffer = vi.fn();

    const host = mountElement(
      createElement(ScriptDiskConflictBanner, {
        scriptPath: "/workspace/permalloy.py",
        diskSha256: "111111111111aaaa",
        bufferSha256: "222222222222bbbb",
        onCompareDiff,
        onReloadFromDisk,
        onKeepBuffer,
      }),
    );

    expect(host.textContent).toContain("permalloy.py");
    act(() => {
      (host.querySelector('button[data-conflict-action="compare_diff"]') as HTMLButtonElement).click();
      (host.querySelector('button[data-conflict-action="reload_from_disk"]') as HTMLButtonElement).click();
      (host.querySelector('button[data-conflict-action="keep_buffer"]') as HTMLButtonElement).click();
    });
    expect(onCompareDiff).toHaveBeenCalledOnce();
    expect(onReloadFromDisk).toHaveBeenCalledOnce();
    expect(onKeepBuffer).toHaveBeenCalledOnce();
  });

  it("renders RUN_LOCKED banner explaining non-executing CST operations remain available", () => {
    const host = mountElement(createElement(ScriptRunLockedBanner, {}));
    expect(host.textContent).toContain("/analyze");
    expect(host.textContent).toContain("/patch");
    expect(host.textContent).toContain("/apply");
  });

  it("renders SCENE_AHEAD_UNPATCHED banner and 409 script_scene_unpatched_conflict compute dialog", () => {
    const onReview = vi.fn();
    const onSync = vi.fn();
    const onFallback = vi.fn();
    const onCancel = vi.fn();

    const bannerHost = mountElement(
      createElement(ScriptUnpatchedDriftBanner, {
        unpatchedCount: 2,
        onReviewInScript: onReview,
        onSyncScript: onSync,
      }),
    );
    expect(bannerHost.textContent).toContain("SCENE_AHEAD_UNPATCHED");
    act(() => {
      (bannerHost.querySelector('button[data-unpatched-action="review"]') as HTMLButtonElement).click();
      (bannerHost.querySelector('button[data-unpatched-action="sync"]') as HTMLButtonElement).click();
    });
    expect(onReview).toHaveBeenCalledOnce();
    expect(onSync).toHaveBeenCalledOnce();

    const dialogHost = mountElement(
      createElement(ScriptUnpatchedComputeDialog, {
        open: true,
        unpatchedItems: [
          {
            op_index: 0,
            scope: "object",
            entity_id: "film",
            field_path: "material.Ms",
            reason: "Protected complex expression 0.89 / MU0",
            editability: { kind: "complex_expr" },
            line: 12,
          },
        ],
        onSyncScript: onSync,
        onComputeCanonicalFallback: onFallback,
        onCancel,
      }),
    );

    expect(dialogHost.textContent).toContain("409 script_scene_unpatched_conflict");
    expect(dialogHost.textContent).toContain("L12");
    expect(dialogHost.textContent).toContain("material.Ms");

    act(() => {
      (
        dialogHost.querySelector(
          'button[data-compute-conflict-action="canonical_fallback"]',
        ) as HTMLButtonElement
      ).click();
    });
    expect(onFallback).toHaveBeenCalledOnce();
  });

  it("renders all 4 disk_write_policy states and R3 consent dialog cleanly", () => {
    const policies: readonly DiskWritePolicy[] = [
      "direct",
      "explicit_save_only",
      "export_copy_only",
      "host_dialog_required",
    ];
    for (const policy of policies) {
      const desc = describeDiskWritePolicy(policy);
      const onAction = vi.fn();
      const host = mountElement(
        createElement(ScriptDiskWritePolicyBanner, {
          policy,
          unsavedToDisk: true,
          onPrimaryAction: onAction,
        }),
      );
      expect(host.textContent).toContain(desc.badge);
      expect(host.textContent).toContain(desc.primaryActionLabel);
      act(() => {
        (host.querySelector(`button[data-disk-policy-action="${policy}"]`) as HTMLButtonElement).click();
      });
      expect(onAction).toHaveBeenCalledOnce();
    }

    const tuple: R3ScriptConsentTuple = {
      sessionScope: "sess-1:scope-a",
      scriptBindingId: "bind-42",
      bindingRevision: 3,
      scriptSha256: "f".repeat(64),
    };
    const onApprove = vi.fn();
    const consentHost = mountElement(
      createElement(ScriptExecuteConsentDialog, {
        open: true,
        scriptPath: "/work/experiment.py",
        tuple,
        onApprove,
        onCancel: vi.fn(),
      }),
    );
    expect(consentHost.textContent).toContain("bind-42 (rev 3)");
    expect(consentHost.textContent).toContain("sess-1:scope-a");
    act(() => {
      (consentHost.querySelector('button[data-r3-action="approve"]') as HTMLButtonElement).click();
    });
    expect(onApprove).toHaveBeenCalledWith(tuple);
  });

  it("distinguishes unmapped GUI edits from Option-A constructs and prevents blind stale-script apply", () => {
    const onReview = vi.fn();
    const onSync = vi.fn();

    // 1. Unmapped GUI fields on a generated script with untouched buffer -> accurate copy & Sync Script from Scene
    const generatedHost = mountElement(
      createElement(ScriptUnpatchedDriftBanner, {
        unpatchedCount: 2,
        unpatchedItems: [
          {
            op_index: 0,
            scope: "base",
            field_path: "study.grid",
            reason: "Not covered by CST patcher",
            editability: { kind: "unmapped" },
            line: null,
          },
        ],
        canRegenerateFromScene: true,
        hasBufferEdits: false,
        onReviewInScript: onReview,
        onSyncScript: onSync,
      }),
    );
    expect(generatedHost.textContent).toContain("could not be patched automatically");
    expect(generatedHost.textContent).not.toContain("Option-A-protected");
    expect(
      generatedHost.querySelector('button[data-unpatched-action="sync"]')?.textContent,
    ).toContain("Sync Script from Scene");

    // 2. Option-A protected construct on an untouched user_file -> Option-A copy & no destructive sync button
    const userFileHost = mountElement(
      createElement(ScriptUnpatchedDriftBanner, {
        unpatchedCount: 1,
        unpatchedItems: [
          {
            op_index: 0,
            scope: "object",
            entity_id: "film",
            field_path: "material.Ms",
            reason: "Loop generated",
            editability: { kind: "loop_generated" },
            line: 7,
          },
        ],
        canRegenerateFromScene: false,
        hasBufferEdits: false,
        onReviewInScript: onReview,
        onSyncScript: onSync,
      }),
    );
    expect(userFileHost.textContent).toContain("Option-A-protected");
    expect(userFileHost.querySelector('button[data-unpatched-action="sync"]')).toBeNull();
  });
});
