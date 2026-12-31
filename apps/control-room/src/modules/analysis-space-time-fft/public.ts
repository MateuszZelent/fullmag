import type { AnalyzeCatalogModuleDescriptor } from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

export const SPACE_TIME_FFT_MODULE_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.space-time-fft",
  title: "Space-Time FFT",
  shortTitle: "Space-Time FFT",
  category: "spin-waves",
  description:
    "Compute 1D S(k, f) or 2D/3D S(kx, ky, f) space-time Fourier spectra on a verified Target scope for downstream Dispersion & IFC views.",
  inputContract: "single-source",
  requiredDatasetKinds: ["time_trajectory"],
  supportsFemNodal: false,
  acceptedReferenceQuantities: ["f_of_k", "f_of_kx_ky"],
  defaultViewKind: "space-time-heatmap",
  defaultViewLabel: "S(k, f) Map",
};

export {
  buildSpaceTimeFftSpec,
  DEFAULT_SPACE_TIME_FFT_PARAMS,
  executeSpaceTimeFftCompute,
  generateSpaceTimeFftPythonScript,
  type SpaceTimeFftComputeRunner,
  type SpaceTimeFftInstanceParams,
  type SpaceTimeFftMode,
  type SpaceTimeFftPreflightInput,
  type SpaceTimeFftPublishedOutput,
  type SpaceTimeFftSpecBuildResult,
} from "./spaceTimeFftModel";
export {
  SpaceTimeFftWorkspace,
  type SpaceTimeFftWorkspaceProps,
} from "./components/SpaceTimeFftWorkspace";
export { computeSpaceTimeFft, cancelSpaceTimeFft } from "./computeSpaceTimeInstance";
export { spaceTimeFftAnalysisPlugin } from "./spaceTimeFftAnalysisPlugin";
