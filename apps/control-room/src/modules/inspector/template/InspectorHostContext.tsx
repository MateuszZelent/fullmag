"use client";

import { createContext, useContext, type ReactNode } from "react";

import type { workspaceNavigation } from "@/kernel/layout/workspaceNavigation";
import type { InspectorDescriptor } from "../inspectorDescriptor";

export type InspectorHostBreadcrumbSelection = NonNullable<
  InspectorDescriptor["breadcrumbs"][number]["selection"]
>;

export interface InspectorHostContextValue {
  descriptor: InspectorDescriptor;
  /** Only the selection outlet owns the workspace's tab and section address. */
  navigation?: ReturnType<typeof workspaceNavigation>;
  scrollScopeKey?: string | null;
  focusDisabled: boolean;
  onFocus: () => void;
  onSelectBreadcrumb: (selection: InspectorHostBreadcrumbSelection) => void;
  onToggleVisibility: () => void;
}

const InspectorHostContext = createContext<InspectorHostContextValue | null>(null);

export function InspectorHostProvider({
  children,
  value,
}: {
  children: ReactNode;
  value: InspectorHostContextValue;
}): ReactNode {
  return (
    <InspectorHostContext.Provider value={value}>
      {children}
    </InspectorHostContext.Provider>
  );
}

export function useInspectorHostContext(): InspectorHostContextValue | null {
  return useContext(InspectorHostContext);
}
