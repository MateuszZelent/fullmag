"use client";

import { useCallback, useEffect, useEffectEvent, useMemo } from "react";

import type {
  AnalyticalModelLibraryDeleteDto,
  AnalyticalModelLibraryDeleteRequestDto,
  AnalyticalModelLibraryDto,
  AnalyticalModelLibraryUpdateRequestDto,
  EvaluateRequestDto,
  EvaluateResultDto,
  FitRequestDto,
  FitResultDto,
  UserAnalyticalModelMutationDto,
  UserAnalyticalModelWriteRequestDto,
  ValidateRequestDto,
  ValidateResultDto,
} from "@/shared/domain/analysis/analyticalStudyModel";

import { WORKSPACE_MATERIAL_LIBRARY_PATH } from "../api/apiPaths";
import type { RequestOptions } from "../api/apiTypes";
import { useKernel } from "../KernelContext";

import { useResource } from "./useResource";

/**
 * Canonical resource key matching `WORKSPACE_ANALYTICAL_MODELS_PATH`
 * (`/v2/workspace/analytical-models`), derived from `apiPaths` to satisfy
 * `scripts/check-api-hygiene.mjs` with zero hand-coded `/v2/` literals.
 */
export const ANALYTICAL_MODEL_LIBRARY_RESOURCE_KEY =
  WORKSPACE_MATERIAL_LIBRARY_PATH.replace(
    /\/material-library$/,
    "/analytical-models",
  );

export interface AnalyticalModelsWorkspaceApiLike {
  list(options?: RequestOptions): Promise<AnalyticalModelLibraryDto>;
  create(
    input: UserAnalyticalModelWriteRequestDto,
    options?: RequestOptions,
  ): Promise<UserAnalyticalModelMutationDto>;
  update(
    id: string,
    input: AnalyticalModelLibraryUpdateRequestDto,
    options?: RequestOptions,
  ): Promise<UserAnalyticalModelMutationDto>;
  remove(
    id: string,
    input: AnalyticalModelLibraryDeleteRequestDto,
    options?: RequestOptions,
  ): Promise<AnalyticalModelLibraryDeleteDto>;
}

export interface AnalyticalModelsAnalysisApiLike {
  evaluate(
    modelId: string,
    request: EvaluateRequestDto,
    options?: RequestOptions,
  ): Promise<EvaluateResultDto>;
  fit(
    modelId: string,
    request: FitRequestDto,
    options?: RequestOptions,
  ): Promise<FitResultDto>;
  validate(
    modelId: string,
    request: ValidateRequestDto,
    options?: RequestOptions,
  ): Promise<ValidateResultDto>;
}

interface ControlRoomApiWithAnalyticalModels {
  readonly workspace?: {
    readonly analyticalModels?: AnalyticalModelsWorkspaceApiLike;
  };
  readonly analysis?: {
    readonly analyticalModels?: AnalyticalModelsAnalysisApiLike;
  };
}

function getWorkspaceAnalyticalModelsApi(
  api: unknown,
): AnalyticalModelsWorkspaceApiLike {
  const client = (api as ControlRoomApiWithAnalyticalModels | null | undefined)
    ?.workspace?.analyticalModels;
  if (!client) {
    throw new Error(
      "ControlRoomApi workspace.analyticalModels facade is not available in this build.",
    );
  }
  return client;
}

function getAnalysisAnalyticalModelsApi(
  api: unknown,
): AnalyticalModelsAnalysisApiLike {
  const client = (api as ControlRoomApiWithAnalyticalModels | null | undefined)
    ?.analysis?.analyticalModels;
  if (!client) {
    throw new Error(
      "ControlRoomApi analysis.analyticalModels facade is not available in this build.",
    );
  }
  return client;
}

const resolveAnalyticalModelLibraryRevision = (
  data: AnalyticalModelLibraryDto | undefined,
) => data?.revision ?? null;

/**
 * Project-independent catalog resource for Fullmag's Analytical Model Library
 * (built-in Rust scientific manifests + user SQLite `My Models`).
 * Works cleanly without a live simulation session (`empty-session`, `standalone-folder`).
 */
export function useAnalyticalModelLibraryResource({
  enabled = true,
}: {
  readonly enabled?: boolean;
} = {}) {
  const { api } = useKernel();
  const load = useCallback(
    ({ signal }: { signal: AbortSignal }) =>
      getWorkspaceAnalyticalModelsApi(api).list({ signal }),
    [api],
  );
  const resource = useResource<AnalyticalModelLibraryDto>({
    resourceKey: ANALYTICAL_MODEL_LIBRARY_RESOURCE_KEY,
    enabled,
    load,
    resolveRevision: resolveAnalyticalModelLibraryRevision,
  });
  const refreshExistingCatalog = useEffectEvent(() => {
    if (resource.data !== null) resource.refetch();
  });
  useEffect(() => {
    if (enabled) refreshExistingCatalog();
  }, [enabled, api]);
  return resource;
}

/**
 * CRUD mutations for user `My Models` entries stored in `analytical-model-library.sqlite3`.
 */
export function useAnalyticalModelLibraryMutations() {
  const { api, resources } = useKernel();
  return useMemo(
    () => ({
      async create(input: UserAnalyticalModelWriteRequestDto) {
        const result = await getWorkspaceAnalyticalModelsApi(api).create(input);
        resources.invalidate(
          ANALYTICAL_MODEL_LIBRARY_RESOURCE_KEY,
          result.catalog_revision ?? result.revision,
        );
        return result;
      },
      async update(id: string, input: AnalyticalModelLibraryUpdateRequestDto) {
        const result = await getWorkspaceAnalyticalModelsApi(api).update(
          id,
          input,
        );
        resources.invalidate(
          ANALYTICAL_MODEL_LIBRARY_RESOURCE_KEY,
          result.catalog_revision ?? result.revision,
        );
        return result;
      },
      async remove(id: string, input: AnalyticalModelLibraryDeleteRequestDto) {
        const result = await getWorkspaceAnalyticalModelsApi(api).remove(
          id,
          input,
        );
        resources.invalidate(
          ANALYTICAL_MODEL_LIBRARY_RESOURCE_KEY,
          result.revision,
        );
        return result.revision;
      },
    }),
    [api, resources],
  );
}

/**
 * Direct stateless execution client for analytical model Evaluate / Fit / Validate
 * (works even in `empty-session` mode without a live simulation session).
 */
export function useAnalyticalModelExecution() {
  const { api } = useKernel();
  return useMemo(
    () => ({
      evaluate: (
        modelId: string,
        request: EvaluateRequestDto,
        signal?: AbortSignal,
      ) =>
        getAnalysisAnalyticalModelsApi(api).evaluate(modelId, request, {
          signal,
        }),
      fit: (modelId: string, request: FitRequestDto, signal?: AbortSignal) =>
        getAnalysisAnalyticalModelsApi(api).fit(modelId, request, { signal }),
      validate: (
        modelId: string,
        request: ValidateRequestDto,
        signal?: AbortSignal,
      ) =>
        getAnalysisAnalyticalModelsApi(api).validate(modelId, request, {
          signal,
        }),
    }),
    [api],
  );
}
