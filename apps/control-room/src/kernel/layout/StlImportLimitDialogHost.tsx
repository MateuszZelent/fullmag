"use client";

import { useEffect, useSyncExternalStore } from "react";

import { ScriptImportLimitDialog } from "@/shared/domain/limits/ScriptImportLimitDialog";

import { stlImportLimitPrompt } from "../authoring/stlImportLimitPrompt";
import { useKernel } from "../KernelContext";
import { sessionRequestScopeKey } from "../resources/sessionResourceIdentity";
import { useSessionResourceIdentity } from "../resources/useSessionStatus";

export function StlImportLimitDialogHost() {
  const { api } = useKernel();
  const scopeKey = sessionRequestScopeKey(useSessionResourceIdentity());
  const store = stlImportLimitPrompt(api);
  const request = useSyncExternalStore(store.subscribe, store.getSnapshot, store.getServerSnapshot);
  const current = request?.scopeKey === scopeKey ? request : null;

  useEffect(() => store.mount(), [store]);
  useEffect(() => {
    if (request && request !== current) store.settle(request, "cancel");
  }, [store, request, current]);

  return current ? (
    <ScriptImportLimitDialog
      challenge={current.challenge}
      open
      scopeLabel="STL surface"
      onDecision={(decision) => store.settle(current, decision)}
      onOpenChange={(open) => {
        if (!open) store.settle(current, "cancel");
      }}
    />
  ) : null;
}
