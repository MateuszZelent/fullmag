// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

import type { Catalog } from "./microLabActivity";
import { MicroLabPoolLaunchForm } from "./MicroLabPoolLaunchForm";

it("uses the Fullmag minimum as default and minimum for a new manual PCSS pool", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const host = document.createElement("div");
  const root = createRoot(host);
  const onCreatePool = vi.fn(async () => null);
  try {
    await act(async () => root.render(<MicroLabPoolLaunchForm
      catalog={{
        operation: "catalog",
        enabled: true,
        workers: [],
        partitions: ["standard"],
        projects: [{ id: 8, name: "Magnetics" }],
      } as unknown as Catalog}
      pending={false}
      poolError={null}
      onCreatePool={onCreatePool}
      onCreated={vi.fn()}
    />));

    const cpu = host.querySelector<HTMLInputElement>('input[name="num_cpus"]')!;
    const ram = host.querySelector<HTMLInputElement>('input[name="memory_gb"]')!;
    expect(cpu).toMatchObject({ value: "10", min: "10" });
    expect(ram).toMatchObject({ value: "24", min: "24" });
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});
