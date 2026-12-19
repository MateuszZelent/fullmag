/** Native ESM is also loaded directly by the browser before the workspace bundle. */
declare module "*/brand/session-assembly.mjs" {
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
