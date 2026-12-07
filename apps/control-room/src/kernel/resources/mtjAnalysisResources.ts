"use client";

import { useCallback, useMemo } from "react";

import {
  ANALYSIS_MTJ_BIAS_CURRENT_SWEEP_PATH,
  ANALYSIS_MTJ_IV_SWEEP_PATH,
  ANALYSIS_MTJ_RF_FREQUENCY_SWEEP_PATH,
  ANALYSIS_MTJ_SPATIAL_FFT_FIELD_PATH,
  ANALYSIS_MTJ_SPATIAL_FFT_PATH,
} from "../api/apiPaths";
import type {
  BinaryResourceResult,
  DecodedSpatialFftField,
  MtjBiasCurrentSweepResource,
  MtjIvSweepResource,
  MtjRfFrequencySweepResource,
  MtjSpatialFftMetadataResource,
  MtjSpatialFftQuery,
} from "../api/apiTypes";
import { useKernel } from "../KernelContext";
import { useResource } from "./useResource";
import { useSessionScopedResourceKey } from "./useSessionScopedResourceKey";

function resolveStagePath(template: string, stageId: string | null | undefined): string {
  const safeStageId = stageId?.trim() ? encodeURIComponent(stageId.trim()) : "__none__";
  return template.replace("{stage_id}", safeStageId);
}

function spatialFftQuerySuffix(query: MtjSpatialFftQuery): string {
  const params = new URLSearchParams();
  if (query.point_index !== undefined) params.set("point_index", String(query.point_index));
  if (query.frequency_hz !== undefined) params.set("frequency_hz", String(query.frequency_hz));
  if (query.window_function !== undefined) params.set("window_function", query.window_function);
  if (query.source_component !== undefined) params.set("source_component", query.source_component);
  const encoded = params.toString();
  return encoded.length > 0 ? `?${encoded}` : "";
}

function sweepRevision(data: {
  manifest?: { status?: string; completed_points?: number; point_count?: number } | null;
  points: unknown[];
}): string {
  const completed = data.manifest?.completed_points ?? data.points.length;
  const status = data.manifest?.status ?? "unknown";
  return `${status}:${completed}:${data.points.length}`;
}

export function useMtjIvSweepResource(
  stageId: string | null | undefined,
  enabled = true,
) {
  const { api } = useKernel();
  const normalizedStageId = stageId?.trim() || null;
  const basePath = resolveStagePath(ANALYSIS_MTJ_IV_SWEEP_PATH, normalizedStageId);
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(basePath);
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) => {
      if (!normalizedStageId) {
        return Promise.reject(new Error("Missing stage_id for MTJ I-V sweep."));
      }
      return api.analysis.mtj.ivSweep(normalizedStageId, { sessionScopeKey, signal });
    },
    [api, normalizedStageId],
  );
  return useResource<MtjIvSweepResource>({
    enabled: enabled && sessionIdentity !== null && normalizedStageId !== null,
    load,
    resolveRevision: sweepRevision,
    resourceKey,
  });
}

export function useMtjBiasCurrentSweepResource(
  stageId: string | null | undefined,
  enabled = true,
) {
  const { api } = useKernel();
  const normalizedStageId = stageId?.trim() || null;
  const basePath = resolveStagePath(ANALYSIS_MTJ_BIAS_CURRENT_SWEEP_PATH, normalizedStageId);
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(basePath);
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) => {
      if (!normalizedStageId) {
        return Promise.reject(new Error("Missing stage_id for MTJ bias-current sweep."));
      }
      return api.analysis.mtj.biasCurrentSweep(normalizedStageId, { sessionScopeKey, signal });
    },
    [api, normalizedStageId],
  );
  return useResource<MtjBiasCurrentSweepResource>({
    enabled: enabled && sessionIdentity !== null && normalizedStageId !== null,
    load,
    resolveRevision: sweepRevision,
    resourceKey,
  });
}

export function useMtjRfFrequencySweepResource(
  stageId: string | null | undefined,
  enabled = true,
) {
  const { api } = useKernel();
  const normalizedStageId = stageId?.trim() || null;
  const basePath = resolveStagePath(ANALYSIS_MTJ_RF_FREQUENCY_SWEEP_PATH, normalizedStageId);
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(basePath);
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) => {
      if (!normalizedStageId) {
        return Promise.reject(new Error("Missing stage_id for MTJ RF spin-diode sweep."));
      }
      return api.analysis.mtj.rfFrequencySweep(normalizedStageId, { sessionScopeKey, signal });
    },
    [api, normalizedStageId],
  );
  return useResource<MtjRfFrequencySweepResource>({
    enabled: enabled && sessionIdentity !== null && normalizedStageId !== null,
    load,
    resolveRevision: sweepRevision,
    resourceKey,
  });
}

export function useMtjSpatialFftMetadataResource(
  stageId: string | null | undefined,
  query: MtjSpatialFftQuery = {},
  enabled = true,
) {
  const { api } = useKernel();
  const normalizedStageId = stageId?.trim() || null;
  const basePath = resolveStagePath(ANALYSIS_MTJ_SPATIAL_FFT_PATH, normalizedStageId);
  const querySuffix = useMemo(() => spatialFftQuerySuffix(query), [
    query.point_index,
    query.frequency_hz,
    query.window_function,
    query.source_component,
  ]);
  const { resourceKey: revisionKey, sessionIdentity } = useSessionScopedResourceKey(basePath);
  const { resourceKey } = useSessionScopedResourceKey(`${basePath}${querySuffix}`);
  const stableQuery = useMemo<MtjSpatialFftQuery>(
    () => ({
      point_index: query.point_index,
      frequency_hz: query.frequency_hz,
      window_function: query.window_function,
      source_component: query.source_component,
    }),
    [
      query.point_index,
      query.frequency_hz,
      query.window_function,
      query.source_component,
    ],
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) => {
      if (!normalizedStageId) {
        return Promise.reject(new Error("Missing stage_id for MTJ spatial-FFT metadata."));
      }
      return api.analysis.mtj.spatialFftMetadata(normalizedStageId, stableQuery, {
        sessionScopeKey,
        signal,
      });
    },
    [api, normalizedStageId, stableQuery],
  );
  return useResource<MtjSpatialFftMetadataResource>({
    enabled: enabled && sessionIdentity !== null && normalizedStageId !== null,
    load,
    resolveRevision: (data) =>
      `${data.point_index}:${data.frequency_hz}:${data.window_function}:${data.source_component}:${data.sample_count}`,
    resourceKey,
    revisionKey,
  });
}

export function useMtjSpatialFftFieldResource(
  stageId: string | null | undefined,
  query: MtjSpatialFftQuery = {},
  enabled = true,
) {
  const { api } = useKernel();
  const normalizedStageId = stageId?.trim() || null;
  const metadataPath = resolveStagePath(ANALYSIS_MTJ_SPATIAL_FFT_PATH, normalizedStageId);
  const fieldBasePath = resolveStagePath(ANALYSIS_MTJ_SPATIAL_FFT_FIELD_PATH, normalizedStageId);
  const querySuffix = useMemo(() => spatialFftQuerySuffix(query), [
    query.point_index,
    query.frequency_hz,
    query.window_function,
    query.source_component,
  ]);
  const { resourceKey: revisionKey, sessionIdentity } =
    useSessionScopedResourceKey(metadataPath);
  const { resourceKey } = useSessionScopedResourceKey(`${fieldBasePath}${querySuffix}`);
  const stableQuery = useMemo<MtjSpatialFftQuery>(
    () => ({
      point_index: query.point_index,
      frequency_hz: query.frequency_hz,
      window_function: query.window_function,
      source_component: query.source_component,
    }),
    [
      query.point_index,
      query.frequency_hz,
      query.window_function,
      query.source_component,
    ],
  );
  const load = useCallback(
    ({ sessionScopeKey, signal }: { sessionScopeKey?: string; signal: AbortSignal }) => {
      if (!normalizedStageId) {
        return Promise.reject(new Error("Missing stage_id for MTJ spatial-FFT field."));
      }
      return api.analysis.mtj.spatialFftField(normalizedStageId, stableQuery, {
        sessionScopeKey,
        signal,
      });
    },
    [api, normalizedStageId, stableQuery],
  );
  return useResource<BinaryResourceResult<DecodedSpatialFftField>>({
    enabled: enabled && sessionIdentity !== null && normalizedStageId !== null,
    load,
    resolveRevision: (res) =>
      res.status === "ready"
        ? `${res.etag ?? "no-etag"}:${res.byteLength}`
        : `${res.status}:${res.etag ?? "none"}`,
    resourceKey,
    revisionKey,
  });
}
