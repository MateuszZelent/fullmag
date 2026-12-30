"use client";

import { useCallback, useEffect, useRef, useState } from "react";

import { useKernel } from "@/kernel/KernelContext";
import { sharedResourceRuntimeStore } from "@/kernel/resources/ResourceRuntimeStore";
import { resourceRuntimeKeyForClientScope } from "@/kernel/resources/resourceClientScope";
import { nextWorkspaceRevision, notifyWorkspacePeers, settingResourceKey } from "@/kernel/resources/workspaceSync";
import { useResource } from "@/kernel/resources/useResource";

import {
  TELEMETRY_SETTING_KEY,
  UPDATE_SETTING_KEY,
  parseSettingAnswer,
  telemetryEnabledOf,
  updateNoticeOf,
  type PreferencesState,
  type SettingAnswer,
  type UpdateNotice,
} from "./startPreferences";
import { isRouteMissing } from "./useWorkspaceItems";

export interface StartPreferencesController {
  readonly state: PreferencesState;
  readonly update?: UpdateNotice;
  /** Saves the telemetry choice; resolves to a failure message, or null. */
  readonly setTelemetry: (enabled: boolean) => Promise<string | null>;
  readonly saving: boolean;
}

const unavailable = "This backend does not store settings yet.";

function useSetting(key: string) {
  const { api } = useKernel();
  return useResource<SettingAnswer>({
    resourceKey: settingResourceKey(key),
    abortStaleInflight: true,
    notifyOnError: false,
    retryPolicy: null,
    load: async ({ signal }) => {
      const answer = parseSettingAnswer(await api.workspace.setting(key, { signal }));
      if (answer?.key !== key) throw new Error("Unexpected workspace setting.");
      return answer;
    },
  });
}

function telemetryState(resource: ReturnType<typeof useSetting>): PreferencesState {
  const { data, error } = resource;
  if (error) {
    return { kind: "unavailable", reason: isRouteMissing(error) ? unavailable : "Could not read the preference." };
  }
  if (!data) return { kind: "loading" };
  if (typeof data.value !== "boolean" || !data.writable) {
    return { kind: "unavailable", reason: "This workspace has no writable telemetry preference." };
  }
  return { kind: "ready", telemetryEnabled: telemetryEnabledOf(data) };
}

export function useStartPreferences(): StartPreferencesController {
  const { api, resources } = useKernel();
  const telemetry = useSetting(TELEMETRY_SETTING_KEY);
  const notice = useSetting(UPDATE_SETTING_KEY);
  const state = telemetryState(telemetry);
  const pending = useRef<AbortController | null>(null);
  const [savingFor, setSavingFor] = useState<string | null>(null);

  useEffect(() => () => {
    if (pending.current) {
      pending.current.abort();
      pending.current = null;
      setSavingFor(null);
    }
  }, [api]);

  const ready = state.kind === "ready" && telemetry.status === "ready";
  const setTelemetry = useCallback(
    async (enabled: boolean): Promise<string | null> => {
      if (!ready || pending.current) return null;
      const request = new AbortController();
      pending.current = request;
      setSavingFor(api.resourceCacheScope);
      try {
        const saved = parseSettingAnswer(
          await api.workspace.saveSetting(TELEMETRY_SETTING_KEY, enabled, { signal: request.signal }),
        );
        if (request.signal.aborted) return null;
        if (saved?.key !== TELEMETRY_SETTING_KEY || !saved.writable || saved.value !== enabled) {
          return "Could not save this choice. Try again.";
        }
        // PUT returns the complete stored value. A second GET could fail after a successful save.
        const key = settingResourceKey(TELEMETRY_SETTING_KEY);
        const revision = nextWorkspaceRevision();
        sharedResourceRuntimeStore.updateObservedData(
          resourceRuntimeKeyForClientScope(key, api.resourceCacheScope),
          saved,
          revision,
        );
        resources.invalidate(key, revision);
        notifyWorkspacePeers(api, "telemetry");
        return null;
      } catch {
        return request.signal.aborted ? null : "Could not save this choice. Try again.";
      } finally {
        if (pending.current === request) {
          pending.current = null;
          setSavingFor(null);
        }
      }
    },
    [api, ready, resources],
  );

  return {
    state,
    update: updateNoticeOf(notice.data ?? undefined),
    setTelemetry,
    saving: savingFor === api.resourceCacheScope || telemetry.status === "stale",
  };
}
