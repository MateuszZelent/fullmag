"use client";

import { createContext, useContext } from "react";

import type { RemoteBackendConnection } from "./remoteBackends";

/**
 * Provides the active `RemoteBackendConnection` to the mounted remote
 * workspace shell (including `AppMenuBar`) without mounting an intermediate
 * banner bar above the header card.
 */
export const RemoteBackendContext = createContext<RemoteBackendConnection | null>(null);

export function useActiveRemoteConnection(): RemoteBackendConnection | null {
  return useContext(RemoteBackendContext);
}

export function formatRemoteAuthSummary(
  connection: Pick<RemoteBackendConnection, "authToken" | "useCredentials">,
): string {
  return (
    [
      connection.authToken ? "Bearer" : null,
      connection.useCredentials ? "OAuth cookies" : null,
    ]
      .filter(Boolean)
      .join(" + ") || "No auth"
  );
}
