export {
  assemblyPhase,
  createAssemblyRenderer,
  pieceProgress,
  startupFrame,
  startupProgress,
  paintStartupProgress,
} from "../../../public/brand/session-assembly.mjs";

type StartupCanvas = HTMLCanvasElement & { takeAssemblyClock?: () => number };

/** Claim before measuring so a late module cannot start a second drawing loop. */
export function claimAssemblyCanvas(canvas: StartupCanvas) {
  canvas.setAttribute("data-interactive", "");
  return canvas.takeAssemblyClock?.() ?? 0;
}
