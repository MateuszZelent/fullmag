/** Native ESM is also loaded directly by the browser before the workspace bundle. */
declare module "*/brand/session-assembly.mjs" {
  export type AssemblyMotionMode = "system" | "always" | "off";

  export type AutoplayStopReason =
    | "running"
    | "disposed"
    | "unavailable"
    | "failed"
    | "forced-colors"
    | "app-motion-off"
    | "os-reduced-motion"
    | "paused"
    | "document-hidden"
    | "waiting-first-paint"
    | "logo-ready";

  export interface AssemblyDiagSnapshot {
    protocolVersion: number;
    backend: "initializing" | "worker-offscreen" | "main-thread" | "unavailable";
    fallbackReason: string | null;
    autoplayStopReason: AutoplayStopReason;
    motion: boolean;
    motionMode: AssemblyMotionMode;
    reducedMatches: boolean;
    forcedMatches: boolean;
    paused: boolean;
    animated: boolean;
    moving: boolean;
    failed: boolean;
    unavailable: boolean;
    hidden: boolean;
    assembled: boolean;
    connected: boolean;
    dragging: boolean;
    clockArmed: boolean;
    firstFramePresentedAt: number | null;
    seconds: number;
    t: number;
    phase: string;
    displayed: number;
    target: number;
    renderedFrames: number;
    workerReports: number;
    width: number;
    height: number;
    azimuth: number;
    canvasDrawn: boolean;
    dialogConnected: boolean;
  }

  export interface AssemblyPlayer {
    connect(options: {
      motion: boolean;
      motionMode?: AssemblyMotionMode;
      failed: boolean;
      ready?: boolean;
      onAssemblyChange?: (assembled: boolean) => void;
      onMotionOverride?: (mode: AssemblyMotionMode) => void;
    }): () => void;
    getDisplayed(): number;
    getMotionMode(): AssemblyMotionMode;
    getState(): AssemblyDiagSnapshot;
    requestWorkerDiag(): Promise<Record<string, unknown> | null>;
    playAnyway(options?: { persist?: boolean }): void;
    whenFirstFramePresented(timeoutMs?: number): Promise<void>;
  }

  export function assemblyPlayer(
    canvas: HTMLCanvasElement,
    initialMotion?: boolean,
    initialMotionMode?: AssemblyMotionMode,
    appearanceKey?: string,
  ): AssemblyPlayer | null;
  export function presentAssembly(
    dialog: HTMLDialogElement | null,
    motion: boolean,
    onPresented: () => void,
    motionMode?: AssemblyMotionMode,
  ): (() => void) | undefined;
  export function runAssembly(
    canvas: HTMLCanvasElement | OffscreenCanvas,
    report: (frame: {
      type: "frame";
      phase: string;
      value: number;
      renderedFrames: number;
      rafCallbacks: number;
      seconds: number;
      t: number;
      clockArmed: boolean;
      moving: boolean;
      resetToken: number;
    }) => void,
  ): {
    update(next: Record<string, unknown>): void;
    getDiag(): Record<string, unknown>;
    dispose(): void;
  };
  export function resolveMotionMode(
    raw: unknown,
    fallbackMotion?: boolean,
  ): AssemblyMotionMode;
  export function computeAutoplayStopReason(flags: {
    disposed?: boolean;
    unavailable?: boolean;
    failed?: boolean;
    forcedMatches?: boolean;
    motion?: boolean;
    motionMode?: AssemblyMotionMode;
    reducedMatches?: boolean;
    paused?: boolean;
    hidden?: boolean;
    startup?: boolean;
    clockArmed?: boolean;
  }): AutoplayStopReason;
  export function assemblyStep(previous: number | null, now: number): number;
  export function completionProgress(seconds: number): number;
  export function assemblyPhase(time: number): string;
  export function pieceProgress(time: number, layer: number, piece: number): number;
  export function startupFrame(elapsedSeconds: number): number;
  export function startupPhase(frame: number): string;
  export function startupProgress(frame: number, ready: boolean): number;
  export function paintStartupProgress(bar: HTMLProgressElement | null, value: number): void;
  export function createAssemblyRenderer(
    context: CanvasRenderingContext2D,
  ): (
    time: number,
    width: number,
    height: number,
    light: boolean,
    camera: number,
    failed: boolean,
  ) => void;
}
