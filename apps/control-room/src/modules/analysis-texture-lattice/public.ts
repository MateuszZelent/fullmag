import type { AnalyzeCatalogModuleDescriptor } from "@/kernel/analysis/workspace/analyzeWorkspaceTypes";

export const TEXTURE_LATTICE_MODULE_DESCRIPTOR: AnalyzeCatalogModuleDescriptor = {
  id: "analysis.texture-lattice",
  title: "Texture Lattice",
  shortTitle: "Lattice",
  category: "magnetic-textures",
  description:
    "Voronoi/Delaunay skyrmion and vortex lattices with boundary-excluded 5-7 disclination counting, psi_6/psi_4 order, g(r), S_R(k), and collective MSD modes.",
  inputContract: "single-source",
  requiredDatasetKinds: ["core_trajectory", "time_trajectory"],
  supportsFemNodal: true,
  acceptedReferenceQuantities: [],
  defaultViewKind: "texture-lattice",
  defaultViewLabel: "Lattice & Defects",
};

export {
  buildTextureLatticeDataset,
  selectLatticeSiteById,
  validateTextureLatticeInputs,
  type LatticeDefectRole,
  type TextureLatticeDataset,
  type TextureLatticeSiteRecord,
} from "./textureLatticeInstanceModel";
export {
  TextureLatticeWorkspace,
  type TextureLatticeWorkspaceProps,
} from "./components/TextureLatticeWorkspace";
export { textureLatticeAnalysisPlugin } from "./textureLatticeAnalysisPlugin";
