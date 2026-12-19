/** Native ESM is also loaded directly by the browser before the workspace bundle. */
declare module "*/brand/session-assembly.mjs" {
  export interface AssemblyPlayer {
    connect(options: {
      motion: boolean;
      failed: boolean;
      onAssemblyChange?: (assembled: boolean) => void;
      onMotionChange: (animated: boolean) => void;
    }): void;
    pause(paused: boolean): void;
    rotate(delta: number): void;
    dispose(): void;
  }
  export function assemblyPlayer(canvas: HTMLCanvasElement): AssemblyPlayer | null;
  export function presentAssembly(
    dialog: HTMLDialogElement | null,
    motion: boolean,
    onPresented: () => void,
  ): (() => void) | undefined;
  export function assemblyStep(previous: number | null, now: number): number;
  export function completionProgress(seconds: number): number;
  export function assemblyPhase(time: number): string;
  export function pieceProgress(time: number, layer: number, piece: number): number;
  export function startupPrelude(elapsed: number): { seconds: number; azimuth: number };
  export function startupFrame(elapsedSeconds: number): number;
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
