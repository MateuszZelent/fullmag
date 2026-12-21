import { createContext, type RefObject } from "react";

export const Viewport3DMeshPreviewContext = createContext<{
  enabled: boolean;
  simplified: RefObject<boolean>;
} | null>(null);
