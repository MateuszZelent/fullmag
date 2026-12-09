"use client";

import { useCallback, useEffect, useRef } from "react";
import type { ControlRoomApi } from "../api/ControlRoomApi";
import { analysisRunMatchesSource, extractRunIdFromAnalysisSource, type AnalysisSource } from "../analysis";

export function useFourierModeQuery(
  api: ControlRoomApi | undefined | null,
  source: AnalysisSource | null,
  spectrum: { readonly generationId?: string; readonly runId?: string },
  component: string,
) {
  const request = useRef<AbortController | null>(null);
  useEffect(() => () => request.current?.abort(), [api, source, spectrum, component]);
  const query = useCallback(async (k: readonly [number, number, number], minHz: number, maxHz: number) => {
    request.current?.abort();
    const controller = new AbortController();
    request.current = controller;
    if (!analysisRunMatchesSource(spectrum.runId, source)) return null;
    const run = spectrum.runId ?? extractRunIdFromAnalysisSource(source);
    const runId = run && run !== "current" && run !== "run:current" ? run : null;
    if (!api || (source?.kind === "saved-run" && !runId)) return null;
    try {
      const result = await api.analysis.eigen.fourierQuery(runId, {
        kx: k[0], ky: k[1], kz: k[2], component,
        f_min_hz: minHz, f_max_hz: maxHz, generation_id: spectrum.generationId,
        folder_path: source?.kind === "saved-run" ? source.folderPath : undefined,
        project_id: source?.kind === "saved-run" ? source.projectId : undefined,
      }, { signal: controller.signal, sessionScopeKey: api.getSessionScopeKey() ?? undefined });
      if (controller.signal.aborted) return null;
      if (result.status !== "ready" || (spectrum.generationId && result.generation_id !== spectrum.generationId)
          || (runId && result.run_id !== runId)) throw new Error("Fourier result identity mismatch");
      return result;
    } catch (error) {
      if (controller.signal.aborted) return null;
      throw error;
    }
  }, [api, component, source, spectrum]);
  return api?.analysis?.eigen?.fourierQuery ? query : null;
}
