"use client";

import { createContext, useContext, type ReactNode } from "react";

import type { WorkspaceSessionMode } from "./workspaceSessionMode";

export type WorkspaceContentScope = "project" | "session";

// Presentation scope is derived by the shell; it is not runtime capability
// or another global state store. Session remains the existing default.
const WorkspaceContentScopeContext = createContext<WorkspaceContentScope>("session");
const WorkspaceSessionModeContext = createContext<WorkspaceSessionMode>("live-session");

export function WorkspaceContentScopeProvider({
  children,
  scope,
  sessionMode,
}: {
  children: ReactNode;
  scope: WorkspaceContentScope;
  sessionMode?: WorkspaceSessionMode;
}) {
  const resolvedMode: WorkspaceSessionMode =
    sessionMode ?? (scope === "project" ? "project-readonly" : "live-session");
  return (
    <WorkspaceContentScopeContext.Provider value={scope}>
      <WorkspaceSessionModeContext.Provider value={resolvedMode}>
        {children}
      </WorkspaceSessionModeContext.Provider>
    </WorkspaceContentScopeContext.Provider>
  );
}

export function useWorkspaceContentScope(): WorkspaceContentScope {
  return useContext(WorkspaceContentScopeContext);
}

export function useWorkspaceSessionMode(): WorkspaceSessionMode {
  return useContext(WorkspaceSessionModeContext);
}
