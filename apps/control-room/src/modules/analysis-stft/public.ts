import type { AnalyzeCatalogModuleDescriptor } from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

export const STFT_MODULE_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.stft",
  title: "Spectrogram STFT",
  shortTitle: "STFT",
  category: "time-domain",
  description:
    "Compute short-time Fourier spectrograms P(t, f) on uniformly sampled FDM or FEM physical-ROI trajectories.",
  inputContract: "single-source",
  requiredDatasetKinds: ["time_trajectory", "stft_spectrogram"],
  supportsFemNodal: true,
  acceptedReferenceQuantities: ["f0_scalar"],
  defaultViewKind: "stft-spectrogram",
  defaultViewLabel: "Spectrogram",
};

export {
  buildStftSpec,
  DEFAULT_STFT_PARAMS,
  executeStftCompute,
  generateStftPythonScript,
  type StftComputeRunner,
  type StftInstanceParams,
  type StftPreflightInput,
  type StftPublishedOutput,
  type StftSpecBuildResult,
} from "./stftModel";
export { StftWorkspace, type StftWorkspaceProps } from "./components/StftWorkspace";
export { stftAnalysisPlugin } from "./stftAnalysisPlugin";
