"use client";

import { useCallback } from "react";

import {
  MODEL_EXCHANGE_BIAS_INTERFACES_PATH,
  MODEL_EXTERNAL_CIRCUITS_PATH,
  MODEL_INTERFACIAL_ANISOTROPIES_PATH,
  MODEL_TUNNEL_BARRIERS_PATH,
} from "../api/apiPaths";
import type {
  ExchangeBiasListResource,
  ExternalCircuitListResource,
  InterfacialAnisotropyListResource,
  MtjValidationRequest,
  MtjValidationResponse,
  TunnelBarrierListResource,
} from "../api/apiTypes";
import type { ControlRoomApi } from "../api/ControlRoomApi";
import { useKernel } from "../KernelContext";
import { useResource } from "./useResource";
import { useSessionScopedResourceKey } from "./useSessionScopedResourceKey";

function useMtjCollectionResource<TData extends { scene_revision: number }>(
  path: string,
  loader: (
    api: ControlRoomApi,
    context: { sessionScopeKey?: string; signal: AbortSignal },
  ) => Promise<TData>,
  enabled = true,
) {
  const { api } = useKernel();
  const { resourceKey, sessionIdentity } = useSessionScopedResourceKey(path);
  const load = useCallback(
    (context: { sessionScopeKey?: string; signal: AbortSignal }) =>
      loader(api, context),
    [api, loader],
  );
  return useResource<TData>({
    enabled: enabled && sessionIdentity !== null,
    load,
    resolveRevision: (data) => data.scene_revision,
    resourceKey,
  });
}

const loadTunnelBarriers = (
  api: ControlRoomApi,
  context: { sessionScopeKey?: string; signal: AbortSignal },
) => api.model.tunnelBarriers(context);

const loadExchangeBiasInterfaces = (
  api: ControlRoomApi,
  context: { sessionScopeKey?: string; signal: AbortSignal },
) => api.model.exchangeBiasInterfaces(context);

const loadInterfacialAnisotropies = (
  api: ControlRoomApi,
  context: { sessionScopeKey?: string; signal: AbortSignal },
) => api.model.interfacialAnisotropies(context);

const loadExternalCircuits = (
  api: ControlRoomApi,
  context: { sessionScopeKey?: string; signal: AbortSignal },
) => api.model.externalCircuits(context);

export function useTunnelBarriersResource(enabled = true) {
  return useMtjCollectionResource<TunnelBarrierListResource>(
    MODEL_TUNNEL_BARRIERS_PATH,
    loadTunnelBarriers,
    enabled,
  );
}

export function useExchangeBiasInterfacesResource(enabled = true) {
  return useMtjCollectionResource<ExchangeBiasListResource>(
    MODEL_EXCHANGE_BIAS_INTERFACES_PATH,
    loadExchangeBiasInterfaces,
    enabled,
  );
}

export function useInterfacialAnisotropiesResource(enabled = true) {
  return useMtjCollectionResource<InterfacialAnisotropyListResource>(
    MODEL_INTERFACIAL_ANISOTROPIES_PATH,
    loadInterfacialAnisotropies,
    enabled,
  );
}

export function useExternalCircuitsResource(enabled = true) {
  return useMtjCollectionResource<ExternalCircuitListResource>(
    MODEL_EXTERNAL_CIRCUITS_PATH,
    loadExternalCircuits,
    enabled,
  );
}

export function useValidateMtjCandidate() {
  const { api } = useKernel();
  return useCallback(
    (request: MtjValidationRequest, signal?: AbortSignal): Promise<MtjValidationResponse> =>
      api.model.validateMtj(request, signal ? { signal } : undefined),
    [api],
  );
}
