import { createContext, useContext } from "react";

export const PortalReadOnly = createContext(false);

export function usePortalReadOnly(): boolean {
  return useContext(PortalReadOnly);
}
