import {
  validateTextureModuleInputs,
  type TextureInputDescriptor,
  type TextureInputValidationResult,
} from "@/shared/domain/analysis/magneticTextureInstances";

export type LatticeDefectRole =
  | "bulk_6"
  | "defect_5"
  | "defect_7"
  | "boundary_excluded"
  | "vacancy_neighbor";

export interface TextureLatticeSiteRecord {
  readonly siteId: string;
  readonly trackId: string;
  readonly xM: number;
  readonly yM: number;
  readonly diskCenterXM?: number | null;
  readonly diskCenterYM?: number | null;
  readonly coordinationNumber: number;
  readonly isBoundaryCell: boolean;
  readonly psi6Re: number;
  readonly psi6Im: number;
  readonly psi4Re: number;
  readonly psi4Im: number;
  readonly voronoiPolygonM: readonly (readonly [number, number])[];
}

export interface TextureLatticeDataset {
  readonly sourceLabel: string;
  readonly datasetRevision: string;
  readonly sites: readonly (TextureLatticeSiteRecord & {
    readonly defectRole: LatticeDefectRole;
    readonly psi6Abs: number;
    readonly psi4Abs: number;
  })[];
  readonly delaunayEdges: readonly (readonly [number, number])[];
  /** Magnitude of complex population mean |<psi_6>| over bulk sites. */
  readonly globalPsi6Abs: number;
  /** Population mean of local magnitudes <|psi_6|> over bulk sites. */
  readonly meanLocalPsi6Abs: number;
  /** Magnitude of complex population mean |<psi_4>| over bulk sites. */
  readonly globalPsi4Abs: number;
  readonly latticeConstantMeanM: number;
  readonly bulkDefect5Count: number;
  readonly bulkDefect7Count: number;
  readonly disclination57Pairs: number;
  readonly boundaryExcludedCount: number;
  readonly pairCorrelationR_M: readonly number[];
  readonly pairCorrelationG: readonly number[];
  readonly structureFactorKxRadPerM: readonly number[];
  readonly structureFactorKyRadPerM: readonly number[];
  readonly structureFactorS: readonly number[];
  readonly collectiveTimeS: readonly number[];
  readonly labDriftRmsM: readonly number[];
  readonly comovingResidualRmsM: readonly number[];
  readonly collectiveFrequenciesHz: readonly number[];
  readonly collectivePower: readonly number[];
}

export function validateTextureLatticeInputs(
  inputs: readonly TextureInputDescriptor[],
): TextureInputValidationResult {
  return validateTextureModuleInputs("analysis.texture-lattice", inputs);
}

/**
 * Classifies Voronoi/Delaunay coordination roles while strictly excluding boundary cells
 * from bulk 5-7 disclination counts and computing |<psi_6>|, <|psi_6|>, and |<psi_4>|
 * over interior sites (physics note 1082, Spec 35 §2.1).
 */
export function buildTextureLatticeDataset(params: {
  readonly sourceLabel: string;
  readonly datasetRevision: string;
  readonly sites: readonly TextureLatticeSiteRecord[];
  readonly delaunayEdges: readonly (readonly [number, number])[];
  readonly latticeConstantMeanM: number;
  readonly pairCorrelationR_M?: readonly number[];
  readonly pairCorrelationG?: readonly number[];
  readonly structureFactorKxRadPerM?: readonly number[];
  readonly structureFactorKyRadPerM?: readonly number[];
  readonly structureFactorS?: readonly number[];
  readonly collectiveTimeS?: readonly number[];
  readonly labDriftRmsM?: readonly number[];
  readonly comovingResidualRmsM?: readonly number[];
  readonly collectiveFrequenciesHz?: readonly number[];
  readonly collectivePower?: readonly number[];
}): TextureLatticeDataset {
  let bulkCount = 0;
  let sumPsi6Re = 0;
  let sumPsi6Im = 0;
  let sumPsi6Abs = 0;
  let sumPsi4Re = 0;
  let sumPsi4Im = 0;
  let bulkDefect5Count = 0;
  let bulkDefect7Count = 0;
  let boundaryExcludedCount = 0;

  const classifiedSites = params.sites.map((site) => {
    const psi6Abs = Math.hypot(site.psi6Re, site.psi6Im);
    const psi4Abs = Math.hypot(site.psi4Re, site.psi4Im);

    let defectRole: LatticeDefectRole;
    if (site.isBoundaryCell) {
      defectRole = "boundary_excluded";
      boundaryExcludedCount += 1;
    } else {
      bulkCount += 1;
      sumPsi6Re += site.psi6Re;
      sumPsi6Im += site.psi6Im;
      sumPsi6Abs += psi6Abs;
      sumPsi4Re += site.psi4Re;
      sumPsi4Im += site.psi4Im;

      if (site.coordinationNumber === 6) {
        defectRole = "bulk_6";
      } else if (site.coordinationNumber === 5) {
        defectRole = "defect_5";
        bulkDefect5Count += 1;
      } else if (site.coordinationNumber === 7) {
        defectRole = "defect_7";
        bulkDefect7Count += 1;
      } else {
        defectRole = "vacancy_neighbor";
      }
    }

    return {
      ...site,
      defectRole,
      psi6Abs,
      psi4Abs,
    };
  });

  // Count adjacent 5-7 bulk disclination pairs along Delaunay edges
  let disclination57Pairs = 0;
  for (const [i, j] of params.delaunayEdges) {
    const a = classifiedSites[i];
    const b = classifiedSites[j];
    if (!a || !b) continue;
    if (
      (a.defectRole === "defect_5" && b.defectRole === "defect_7") ||
      (a.defectRole === "defect_7" && b.defectRole === "defect_5")
    ) {
      disclination57Pairs += 1;
    }
  }

  const globalPsi6Abs =
    bulkCount > 0 ? Math.hypot(sumPsi6Re / bulkCount, sumPsi6Im / bulkCount) : 0;
  const meanLocalPsi6Abs = bulkCount > 0 ? sumPsi6Abs / bulkCount : 0;
  const globalPsi4Abs =
    bulkCount > 0 ? Math.hypot(sumPsi4Re / bulkCount, sumPsi4Im / bulkCount) : 0;

  return {
    sourceLabel: params.sourceLabel,
    datasetRevision: params.datasetRevision,
    sites: classifiedSites,
    delaunayEdges: params.delaunayEdges,
    globalPsi6Abs,
    meanLocalPsi6Abs,
    globalPsi4Abs,
    latticeConstantMeanM: params.latticeConstantMeanM,
    bulkDefect5Count,
    bulkDefect7Count,
    disclination57Pairs,
    boundaryExcludedCount,
    pairCorrelationR_M: params.pairCorrelationR_M ?? [],
    pairCorrelationG: params.pairCorrelationG ?? [],
    structureFactorKxRadPerM: params.structureFactorKxRadPerM ?? [],
    structureFactorKyRadPerM: params.structureFactorKyRadPerM ?? [],
    structureFactorS: params.structureFactorS ?? [],
    collectiveTimeS: params.collectiveTimeS ?? [],
    labDriftRmsM: params.labDriftRmsM ?? [],
    comovingResidualRmsM: params.comovingResidualRmsM ?? [],
    collectiveFrequenciesHz: params.collectiveFrequenciesHz ?? [],
    collectivePower: params.collectivePower ?? [],
  };
}

export function selectLatticeSiteById(
  dataset: TextureLatticeDataset,
  siteId: string | null,
): TextureLatticeDataset["sites"][number] | null {
  if (!siteId) return null;
  return dataset.sites.find((site) => site.siteId === siteId) ?? null;
}
