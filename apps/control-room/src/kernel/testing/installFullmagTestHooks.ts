export interface FullmagTestHookSessionScope {
  readonly session_id: string;
  readonly session_epoch: string;
  readonly request_scope_epoch: string;
}

export type Viewport3DCameraProjectionKind = "perspective" | "orthographic";

export interface Viewport3DCameraSnapshot {
  position: [number, number, number];
  target: [number, number, number];
  up: [number, number, number];
  zoom: number;
  projection: Viewport3DCameraProjectionKind;
}

export interface Viewport3DCameraPoseInput {
  readonly position: readonly [number, number, number];
  readonly target: readonly [number, number, number];
  readonly up?: readonly [number, number, number];
  readonly zoom?: number;
  readonly projection?: Viewport3DCameraProjectionKind;
}

export interface FullmagTestHookWebGLHealth {
  hasContext: boolean;
  isContextLost: boolean;
  renderer: string;
  drawingBuffer: [number, number];
}

export interface FullmagControlRoomTestHooks {
  readonly version: "1.0.0";
  getSessionScope(): FullmagTestHookSessionScope | null;
  getSceneRevision(): number | null;
  getViewport3DCamera(): Viewport3DCameraSnapshot | null;
  setViewport3DCamera(pose: Viewport3DCameraPoseInput): Promise<void>;
  getWebGLHealth(): FullmagTestHookWebGLHealth | null;
  getCodeMirrorView(slotId?: string): unknown | null;
}

export interface TestHookProviders {
  readonly isDev?: boolean;
  getSessionScope(): FullmagTestHookSessionScope | null;
  getSceneRevision(): number | null;
  getViewport3DCamera?(): Viewport3DCameraSnapshot | null;
  setViewport3DCamera?(pose: Viewport3DCameraPoseInput): Promise<void>;
  getWebGLHealth?(): FullmagTestHookWebGLHealth | null;
  getCodeMirrorView?(slotId?: string): unknown | null;
}

export interface Viewport3DTestHookProvider {
  getCamera(): Viewport3DCameraSnapshot | null;
  setCamera(pose: Viewport3DCameraPoseInput): Promise<void>;
  getWebGLHealth(): FullmagTestHookWebGLHealth | null;
}

export interface MinimalWebGLContextLike {
  readonly RENDERER: number;
  readonly drawingBufferWidth: number;
  readonly drawingBufferHeight: number;
  isContextLost(): boolean;
  getExtension(name: string): unknown;
  getParameter(pname: number): unknown;
}

export interface AnimationFrameSchedulerLike {
  requestAnimationFrame?: (callback: (timestamp: number) => void) => number;
}

declare global {
  interface Window {
    __FULLMAG_TEST_HOOKS__?: FullmagControlRoomTestHooks;
  }
}

interface RegisteredCodeMirrorEntry {
  readonly slotId: string;
  readonly aliases: ReadonlySet<string>;
  readonly view: unknown;
}

interface RegisteredViewport3DEntry {
  readonly slotId: string;
  readonly provider: Viewport3DTestHookProvider;
}

const registeredCodeMirrorEntries: RegisteredCodeMirrorEntry[] = [];
const registeredViewport3DEntries: RegisteredViewport3DEntry[] = [];

export function registerTestHookCodeMirrorView(
  slotId: string,
  view: unknown,
  aliases: readonly string[] = [],
): () => void {
  const normalizedSlotId = slotId.trim() || "script-editor";
  const aliasSet = new Set<string>(
    aliases.map((alias) => alias.trim()).filter((alias) => alias.length > 0),
  );
  const entry: RegisteredCodeMirrorEntry = {
    slotId: normalizedSlotId,
    aliases: aliasSet,
    view,
  };
  registeredCodeMirrorEntries.push(entry);
  return () => {
    const index = registeredCodeMirrorEntries.indexOf(entry);
    if (index >= 0) {
      registeredCodeMirrorEntries.splice(index, 1);
    }
  };
}

export function readTestHookCodeMirrorView(slotId?: string): unknown | null {
  if (registeredCodeMirrorEntries.length === 0) {
    return null;
  }
  const requested = typeof slotId === "string" ? slotId.trim() : "";
  if (!requested) {
    for (let i = registeredCodeMirrorEntries.length - 1; i >= 0; i -= 1) {
      const entry = registeredCodeMirrorEntries[i];
      if (!entry) continue;
      const candidate = entry.view as {
        hasFocus?: unknown;
      } | null;
      if (candidate && candidate.hasFocus === true) {
        return entry.view;
      }
    }
    return (
      registeredCodeMirrorEntries[registeredCodeMirrorEntries.length - 1]
        ?.view ?? null
    );
  }

  for (let i = registeredCodeMirrorEntries.length - 1; i >= 0; i -= 1) {
    const entry = registeredCodeMirrorEntries[i];
    if (entry && entry.slotId === requested) {
      return entry.view;
    }
  }
  for (let i = registeredCodeMirrorEntries.length - 1; i >= 0; i -= 1) {
    const entry = registeredCodeMirrorEntries[i];
    if (entry && entry.aliases.has(requested)) {
      return entry.view;
    }
  }
  return null;
}

export function registerTestHookViewport3D(
  slotIdOrProvider: string | Viewport3DTestHookProvider,
  maybeProvider?: Viewport3DTestHookProvider,
): () => void {
  const slotId =
    typeof slotIdOrProvider === "string"
      ? slotIdOrProvider.trim() || "viewport-main"
      : "viewport-main";
  const provider =
    typeof slotIdOrProvider === "string" ? maybeProvider : slotIdOrProvider;
  if (!provider) {
    throw new Error("Viewport3DTestHookProvider is required.");
  }
  const entry: RegisteredViewport3DEntry = {
    slotId,
    provider,
  };
  registeredViewport3DEntries.push(entry);
  return () => {
    const index = registeredViewport3DEntries.indexOf(entry);
    if (index >= 0) {
      registeredViewport3DEntries.splice(index, 1);
    }
  };
}

function activeViewport3DProvider(): Viewport3DTestHookProvider | null {
  if (registeredViewport3DEntries.length === 0) {
    return null;
  }
  for (let i = registeredViewport3DEntries.length - 1; i >= 0; i -= 1) {
    const entry = registeredViewport3DEntries[i];
    if (entry && entry.slotId === "viewport-main") {
      return entry.provider;
    }
  }
  return (
    registeredViewport3DEntries[registeredViewport3DEntries.length - 1]
      ?.provider ?? null
  );
}

export function readTestHookViewport3DCamera(): Viewport3DCameraSnapshot | null {
  return activeViewport3DProvider()?.getCamera() ?? null;
}

export async function setTestHookViewport3DCamera(
  pose: Viewport3DCameraPoseInput,
): Promise<void> {
  const provider = activeViewport3DProvider();
  if (!provider) {
    throw new Error("Viewport 3D test hook provider is not mounted.");
  }
  await provider.setCamera(pose);
}

export function readTestHookWebGLHealth(): FullmagTestHookWebGLHealth | null {
  return activeViewport3DProvider()?.getWebGLHealth() ?? null;
}

export function clearRegisteredTestHookProviders(): void {
  registeredCodeMirrorEntries.length = 0;
  registeredViewport3DEntries.length = 0;
}

export function extractSceneRevisionFromResources(
  sceneData: unknown,
  statusData: unknown,
): number | null {
  let sceneRevision: number | null = null;
  if (sceneData && typeof sceneData === "object") {
    const record = sceneData as {
      readonly revision?: unknown;
      readonly scene_revision?: unknown;
    };
    if (typeof record.revision === "number" && Number.isFinite(record.revision)) {
      sceneRevision = record.revision;
    } else if (
      typeof record.scene_revision === "number" &&
      Number.isFinite(record.scene_revision)
    ) {
      sceneRevision = record.scene_revision;
    }
  }

  let statusRevision: number | null = null;
  if (statusData && typeof statusData === "object") {
    const resources = (
      statusData as {
        readonly resources?: { readonly scene_revision?: unknown };
      }
    ).resources;
    if (
      resources &&
      typeof resources.scene_revision === "number" &&
      Number.isFinite(resources.scene_revision)
    ) {
      statusRevision = resources.scene_revision;
    }
  }

  if (sceneRevision !== null && statusRevision !== null) {
    return Math.max(sceneRevision, statusRevision);
  }
  return sceneRevision ?? statusRevision;
}

export function extractWebGLContextHealth(
  gl: MinimalWebGLContextLike | null | undefined,
): FullmagTestHookWebGLHealth {
  if (!gl) {
    return {
      hasContext: false,
      isContextLost: false,
      renderer: "",
      drawingBuffer: [0, 0],
    };
  }
  const width =
    typeof gl.drawingBufferWidth === "number" && Number.isFinite(gl.drawingBufferWidth)
      ? gl.drawingBufferWidth
      : 0;
  const height =
    typeof gl.drawingBufferHeight === "number" && Number.isFinite(gl.drawingBufferHeight)
      ? gl.drawingBufferHeight
      : 0;
  const isContextLost = Boolean(gl.isContextLost());
  if (isContextLost) {
    return {
      hasContext: true,
      isContextLost: true,
      renderer: "",
      drawingBuffer: [width, height],
    };
  }

  let renderer = "";
  try {
    const debugExt = gl.getExtension("WEBGL_debug_renderer_info") as {
      readonly UNMASKED_RENDERER_WEBGL?: unknown;
    } | null;
    const unmasked =
      debugExt && typeof debugExt.UNMASKED_RENDERER_WEBGL === "number"
        ? gl.getParameter(debugExt.UNMASKED_RENDERER_WEBGL)
        : null;
    const candidate =
      typeof unmasked === "string" && unmasked.length > 0
        ? unmasked
        : gl.getParameter(gl.RENDERER);
    renderer = typeof candidate === "string" ? candidate : "";
  } catch {
    renderer = "";
  }

  return {
    hasContext: true,
    isContextLost: false,
    renderer,
    drawingBuffer: [width, height],
  };
}

export async function waitForTwoAnimationFrames(
  targetWindow?: AnimationFrameSchedulerLike | null,
  onAfterFirstFrame?: () => void,
): Promise<void> {
  const raf =
    (targetWindow && typeof targetWindow.requestAnimationFrame === "function"
      ? targetWindow.requestAnimationFrame.bind(targetWindow)
      : undefined) ??
    (typeof globalThis.requestAnimationFrame === "function"
      ? globalThis.requestAnimationFrame.bind(globalThis)
      : undefined);

  if (raf) {
    await new Promise<void>((resolve) => {
      raf(() => {
        onAfterFirstFrame?.();
        raf(() => {
          resolve();
        });
      });
    });
    return;
  }

  await Promise.resolve();
  onAfterFirstFrame?.();
  await Promise.resolve();
}

export function shouldEnableFullmagTestHooks(
  targetWindow: unknown,
  isDev = false,
): boolean {
  if (!targetWindow || typeof targetWindow !== "object") {
    return false;
  }
  const config = (
    targetWindow as {
      __FULLMAG_CONFIG__?: { readonly enableTestHooks?: unknown };
    }
  ).__FULLMAG_CONFIG__;
  if (config?.enableTestHooks === true) {
    return true;
  }
  if (isDev && config?.enableTestHooks !== false) {
    return true;
  }
  return false;
}

export function installFullmagTestHooksIfEnabled(
  targetWindow: Window,
  deps: TestHookProviders,
): () => void {
  if (!shouldEnableFullmagTestHooks(targetWindow, deps.isDev === true)) {
    return () => {};
  }

  const hookWindow = targetWindow as Window & {
    __FULLMAG_TEST_HOOKS__?: FullmagControlRoomTestHooks;
  };
  const hooks: FullmagControlRoomTestHooks = Object.freeze({
    version: "1.0.0",
    getSessionScope: () => deps.getSessionScope(),
    getSceneRevision: () => deps.getSceneRevision(),
    getViewport3DCamera: () =>
      (deps.getViewport3DCamera ?? readTestHookViewport3DCamera)(),
    setViewport3DCamera: (pose: Viewport3DCameraPoseInput) =>
      (deps.setViewport3DCamera ?? setTestHookViewport3DCamera)(pose),
    getWebGLHealth: () =>
      (deps.getWebGLHealth ?? readTestHookWebGLHealth)(),
    getCodeMirrorView: (slotId?: string) =>
      (deps.getCodeMirrorView ?? readTestHookCodeMirrorView)(slotId),
  });

  hookWindow.__FULLMAG_TEST_HOOKS__ = hooks;

  return () => {
    if (hookWindow.__FULLMAG_TEST_HOOKS__ === hooks) {
      delete hookWindow.__FULLMAG_TEST_HOOKS__;
    }
  };
}
