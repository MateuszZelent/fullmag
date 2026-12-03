"use client";

import { useThree } from "@react-three/fiber";
import { useEffect } from "react";

import { registerViewport3DCaptureSource } from "../viewport3dImageExport";
import type { Viewport3DBounds } from "../viewport3dRenderModel";

/** Registers the live scene resources used by transparent and annotation-free PNG captures. */
export function Viewport3DCaptureSource({ bounds }: { bounds?: Viewport3DBounds | null }) {
  const { camera, gl, scene } = useThree();

  useEffect(
    () => registerViewport3DCaptureSource(gl.domElement, { bounds, camera, renderer: gl, scene }),
    [bounds, camera, gl, scene],
  );
  return null;
}
