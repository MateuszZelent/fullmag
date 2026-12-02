"use client";

import type { KernelApi } from "@/kernel/types";

import { OpenSavedRunForm } from "../OpenSavedRunForm";

export interface AnalyzeSectionProps {
  readonly kernel: KernelApi;
}

/**
 * Dedicated Start Screen section for sessionless Analyze Studio postprocessing
 * (empty session, external simulation or sweep folder, standalone trajectory,
 * and durable saved runs).
 */
export function AnalyzeSection({ kernel }: AnalyzeSectionProps) {
  return (
    <>
      <header className="fm-start-page-head">
        <div className="fm-start-page-head__copy">
          <span className="fm-start-page-head__eyebrow fm-start-page-head__eyebrow--analyze">
            Offline &amp; Postprocessing
          </span>
          <h1>Analyze Studio</h1>
          <p>
            Launch Analyze Studio with an empty session, open an external FDM/FEM
            simulation or multi-run sweep folder, or inspect a standalone{" "}
            <code>.zarr</code> / <code>.h5</code> trajectory without starting a
            solver.
          </p>
        </div>
      </header>

      <OpenSavedRunForm kernel={kernel} />
    </>
  );
}
