// @vitest-environment jsdom
import { act, useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import { DEFAULT_RELAX_TORQUE_APM } from "@/shared/domain/physics/torqueUnits";
import { RelaxTorquePresetSelect } from "./RelaxTorquePresetSelect";

vi.mock("@/shared/ui/Select", async () => {
  const React = await import("react");
  const Context = React.createContext<{ value: string; change: (value: string) => void }>({ value: "", change: () => {} });
  return {
    Select: ({ value, onValueChange, children }: { value: string; onValueChange: (value: string) => void; children: ReactNode }) => (
      <Context.Provider value={{ value, change: onValueChange }}>{children}</Context.Provider>
    ),
    SelectTrigger: () => null,
    SelectValue: () => null,
    SelectContent: ({ children }: { children: ReactNode }) => {
      const { value, change } = React.useContext(Context);
      return <select value={value} onChange={(event) => change(event.target.value)}>{children}</select>;
    },
    SelectItem: ({ value, children }: { value: string; children: ReactNode }) => <option value={value}>{children}</option>,
  };
});

describe("RelaxTorquePresetSelect", () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  afterEach(() => { act(() => root.unmount()); });

  it("keeps absence visible and writes Medium only when explicitly selected", () => {
    Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
    const changes = vi.fn();
    function Harness() {
      const [threshold, setThreshold] = useState<number | null>(null);
      return <RelaxTorquePresetSelect allowUnset thresholdApm={threshold} onCustom={() => {}}
        onChange={(value) => { changes(value); setThreshold(value); }} />;
    }
    act(() => root.render(<Harness />));
    const select = container.querySelector("select")!;
    const choose = (value: string) => act(() => {
      select.value = value;
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(select.value).toBe("unset");
    choose("custom");
    expect(select.value).toBe("custom");
    expect(changes).not.toHaveBeenCalled();
    choose("medium");
    expect(select.value).toBe("medium");
    expect(changes).toHaveBeenLastCalledWith(DEFAULT_RELAX_TORQUE_APM);
    choose("unset");
    expect(select.value).toBe("unset");
    expect(changes).toHaveBeenLastCalledWith(null);
  });
});
