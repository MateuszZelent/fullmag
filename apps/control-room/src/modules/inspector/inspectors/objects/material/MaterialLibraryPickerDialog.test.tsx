import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";

import { KernelContext } from "@/kernel/KernelContext";
import { installSimulationPreparationTestDom } from "@/kernel/layout/simulationPreparationTestDom.test-support";
import type { KernelApi } from "@/kernel/types";
import type { InspectorActionContext } from "../../../template";
import type { UnifiedObjectMaterialDraft } from "./materialShared";
import { MaterialLibraryPickerDialog } from "./MaterialLibraryPickerDialog";

vi.mock("@radix-ui/react-dialog", () => ({
  Root: ({ children, open }: { children?: ReactNode; open?: boolean }) =>
    open ? <div data-slot="mock-dialog-root">{children}</div> : null,
  Trigger: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Portal: ({ children }: { children?: ReactNode }) => <>{children}</>,
  Overlay: () => <div />,
  Content: ({ children, className }: { children?: ReactNode; className?: string }) => (
    <div role="dialog" className={className}>
      {children}
    </div>
  ),
  Title: ({ children }: { children?: ReactNode }) => <h2>{children}</h2>,
  Description: ({ children }: { children?: ReactNode }) => <p>{children}</p>,
  Close: ({ children }: { children?: ReactNode }) => <>{children}</>,
}));

describe("MaterialLibraryPickerDialog chip layout & contrast (Bug #10b)", () => {
  it("prevents flex crushing on preset rows and uses high-contrast surface tokens on parameter chips", async () => {
    const dom = installSimulationPreparationTestDom();
    const container = dom.document.createElement("div");
    dom.document.body.appendChild(container);
    const root = createRoot(container as unknown as Element);

    const kernel = {
      api: {},
    } as unknown as KernelApi;

    const ctx = {
      draft: {
        isElasticSolidBody: false,
        isMagneticBody: true,
        materialId: "py",
      } as UnifiedObjectMaterialDraft,
      notify: vi.fn(),
      selectNode: vi.fn(),
      setField: vi.fn(),
      setFields: vi.fn(),
    } as unknown as InspectorActionContext<UnifiedObjectMaterialDraft>;

    try {
      await act(async () => {
        root.render(
          <KernelContext.Provider value={kernel}>
            <MaterialLibraryPickerDialog
              ctx={ctx}
              existingIds={["py"]}
              hasActiveModelMaterial={true}
              onOpenFullCatalog={vi.fn()}
            />
          </KernelContext.Provider>,
        );
      });

      const trigger = Array.from(container.querySelectorAll<HTMLButtonElement>("button")).find(
        (button) => button.textContent?.includes("Assign from Library"),
      );
      expect(trigger).toBeDefined();

      await act(async () => {
        trigger?.click();
      });

      const presetButtons = Array.from(
        container.querySelectorAll<HTMLButtonElement>("button[data-preset-id]"),
      );
      expect(presetButtons.length).toBeGreaterThan(0);

      for (const presetButton of presetButtons) {
        expect(presetButton.className).toContain("shrink-0");
        expect(presetButton.className).toContain("whitespace-normal");
      }

      const firstPreset = presetButtons[0]!;
      const chips = Array.from(firstPreset.querySelectorAll("span")).filter((span) =>
        span.className.includes("font-mono"),
      );
      expect(chips.length).toBeGreaterThan(0);
      for (const chip of chips) {
        expect(chip.className).toContain("border-[var(--fm-border-default)]");
        expect(chip.className).toContain("bg-[var(--fm-bg-surface)]");
      }

      const paramSymbol = Array.from(firstPreset.querySelectorAll("span")).find(
        (span) => span.textContent?.trim() === "Ms",
      );
      expect(paramSymbol?.className).toContain("text-[var(--fm-text-secondary)]");
    } finally {
      await act(async () => root.unmount());
      dom.restore();
    }
  });
});
