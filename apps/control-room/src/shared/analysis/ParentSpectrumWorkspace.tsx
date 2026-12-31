"use client";

import type { ComponentType, ReactNode } from "react";

import { Button } from "@/shared/ui/Button";

import { type ParentSpectrum, useParentSpectrum } from "./useParentSpectrum";

interface Props {
  readonly instanceId: string;
  readonly moduleId: "analysis.resonance" | "analysis.dispersion";
  readonly view: ComponentType<ParentSpectrum>;
  readonly children: ReactNode;
}

/** Keep source-based workspaces unmounted while an instance consumes a transform. */
export function ParentSpectrumWorkspace({ instanceId, moduleId, view: View, children }: Props) {
  const input = useParentSpectrum(instanceId, moduleId);
  if (input.kind === "source") return children;
  if (input.kind !== "ready") {
    return (
      <div role="status" className="flex flex-col items-start gap-fm-3 p-fm-3 text-xs text-fm-secondary">
        {input.reason}
        {input.kind === "bind" && (
          <Button type="button" size="sm" variant="primary" onClick={input.bind}>
            Use {input.producer.label} · r{input.producer.resultRevision}
          </Button>
        )}
      </div>
    );
  }
  return (
    <section className="flex min-w-0 flex-col gap-fm-2 p-fm-3">
      <p className="truncate text-xs text-fm-secondary" title={input.dataset.recipe.spec.path}>
        {input.producer.label} · r{input.producer.resultRevision} · {input.dataset.recipe.spec.path}
      </p>
      <View key={JSON.stringify([instanceId, input.dataset.id, input.producer.resultRevision])} {...input} />
    </section>
  );
}
