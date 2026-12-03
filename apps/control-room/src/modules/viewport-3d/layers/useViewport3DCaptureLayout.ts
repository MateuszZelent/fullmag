"use client";

import { useFrame, useThree, type RootState } from "@react-three/fiber";
import { useLayoutEffect, useRef } from "react";

import { registerViewport3DCaptureLayout } from "../viewport3dCaptureCamera";

/** Allows camera-dependent draw layout to follow the one-shot export pose without advancing controls. */
export function useViewport3DCaptureLayout(update: (state: Pick<RootState, "camera" | "size">) => void, capturePriority = 0): void {
  const getState = useThree((state) => state.get);
  const latest = useRef(update);
  useLayoutEffect(() => { latest.current = update; }, [update]);
  useLayoutEffect(() => registerViewport3DCaptureLayout(
    getState().gl.domElement,
    () => latest.current(getState()),
    capturePriority,
  ), [capturePriority, getState]);
  useFrame((state) => latest.current(state));
}
