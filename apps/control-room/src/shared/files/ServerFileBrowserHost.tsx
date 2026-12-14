"use client";

import { useEffect, useRef, useState } from "react";

import type {
  ServerFileBrowserRequest,
  ServerFileBrowserSelection,
} from "@/kernel/runtime/serverFileBrowserBridge";
import type { KernelApi } from "@/kernel/types";

import {
  ServerFileBrowserDialog,
  type ServerFileBrowserDialogSelection,
} from "./ServerFileBrowserDialog";

interface PendingBrowserRequest {
  readonly request: ServerFileBrowserRequest;
  readonly resolve: (selection: ServerFileBrowserSelection | null) => void;
}

/**
 * Registers with `kernel.registerServerFileBrowserHost(...)` and renders
 * `<ServerFileBrowserDialog />` whenever any command or caller invokes
 * `kernel.requestServerFileBrowser(...)`. Mounted inside `KernelProvider` so
 * both local and Remote Tab workspaces share the same server file browser.
 */
export function ServerFileBrowserHost({ kernel }: { readonly kernel: KernelApi }) {
  const [activeRequest, setActiveRequest] = useState<PendingBrowserRequest | null>(
    null,
  );
  const activeRequestRef = useRef<PendingBrowserRequest | null>(null);

  useEffect(() => {
    activeRequestRef.current = activeRequest;
  }, [activeRequest]);

  useEffect(() => {
    const register = kernel.registerServerFileBrowserHost;
    if (typeof register !== "function") return undefined;

    const unregister = register(
      (request) =>
        new Promise<ServerFileBrowserSelection | null>((resolve) => {
          // Cancel any superseded request cleanly before opening the next one.
          if (activeRequestRef.current) {
            activeRequestRef.current.resolve(null);
          }
          const next: PendingBrowserRequest = { request, resolve };
          activeRequestRef.current = next;
          setActiveRequest(next);
        }),
    );

    return () => {
      unregister();
      if (activeRequestRef.current) {
        activeRequestRef.current.resolve(null);
        activeRequestRef.current = null;
      }
    };
  }, [kernel]);

  if (!activeRequest) {
    return null;
  }

  const { request, resolve } = activeRequest;

  const handleOpenChange = (nextOpen: boolean) => {
    if (!nextOpen) {
      if (activeRequestRef.current === activeRequest) {
        activeRequestRef.current = null;
        setActiveRequest(null);
        resolve(null);
      }
    }
  };

  const handleConfirm = (selection: ServerFileBrowserDialogSelection) => {
    if (activeRequestRef.current === activeRequest) {
      activeRequestRef.current = null;
      setActiveRequest(null);
      resolve({
        kind: selection.kind,
        name: selection.name,
        overwrite: selection.overwrite ?? selection.overwriteConfirmed,
        path: selection.path,
        workspaceItemId: selection.workspaceItemId ?? null,
      });
    }
  };

  return (
    <ServerFileBrowserDialog
      acceptExtensions={request.extensions}
      allowCreateFolder={request.allowCreateFolder}
      allowUpload={request.allowUpload}
      api={kernel.api}
      confirmLabel={request.confirmLabel}
      defaultExtension={request.defaultExtension}
      defaultFileName={request.initialFileName}
      initialPath={request.initialPath}
      mode={request.mode}
      onConfirm={handleConfirm}
      onOpenChange={handleOpenChange}
      open
      sessionId={request.sessionId}
      showHidden={request.showHidden}
      title={request.title}
    />
  );
}
