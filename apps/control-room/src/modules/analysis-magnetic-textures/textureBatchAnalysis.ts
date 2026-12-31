import type { FolderBatchAnalysisSource } from "@/kernel/analysis";
import type { ClassifiedTopologicalMode } from "@/shared/domain/analysis/topologicalModes";
import type { TrajectoryFolderScanResponse } from "@/shared/domain/analysis/trajectoryPostprocessingApi";

export interface TextureBatchMember {
  readonly index: number;
  readonly path: string;
  readonly name: string;
  readonly parameterName: string;
  readonly parameterUnit: string;
  readonly parameterValue: number | null;
}

export interface TextureBatchOutcome<T> {
  readonly member: TextureBatchMember;
  readonly result?: T;
  readonly error?: string;
}

/** Only an explicit, consistent manifest sweep can define a comparison series. */
export function textureBatchMembers(source: FolderBatchAnalysisSource,
  scan: TrajectoryFolderScanResponse | null): readonly TextureBatchMember[] {
  const paths = new Set(source.memberPaths);
  const scanned = new Map((scan?.members ?? []).map(member => [member.path, member]));
  const sweep = scan?.detected_sweep;
  const qualified = Boolean(sweep?.source === "manifest" && sweep.name.trim() && sweep.unit.trim() &&
    paths.size === source.memberPaths.length && scanned.size === paths.size &&
    source.memberPaths.every(path => Number.isFinite(scanned.get(path)?.sweep_value)) &&
    new Set(source.memberPaths.map(path => scanned.get(path)?.sweep_value)).size > 1);
  return source.memberPaths.map((path,index) => ({
    index, path, name:scanned.get(path)?.name ?? path.replace(/[\\/]+$/, "").split(/[\\/]/).at(-1) ?? path,
    parameterName:qualified ? sweep!.name : "Unverified parameter",
    parameterUnit:qualified ? sweep!.unit : "",
    parameterValue:qualified ? scanned.get(path)!.sweep_value! : null,
  }));
}

/** Run independent members with bounded concurrency, retaining successes and failures. */
export async function runTextureBatch<T>(members: readonly TextureBatchMember[],
  analyze: (member: TextureBatchMember) => Promise<T>, isCurrent: () => boolean): Promise<readonly TextureBatchOutcome<T>[]> {
  const results: TextureBatchOutcome<T>[] = new Array(members.length);
  let next = 0;
  const worker = async (): Promise<void> => {
    if (!isCurrent() || next >= members.length) return;
    const index = next++;
    const member = members[index]!;
    try {
      results[index] = {member, result:await analyze(member)};
    } catch (error) {
      results[index] = {member, error:error instanceof Error ? error.message : String(error)};
    }
    return worker();
  };
  await Promise.all(Array.from({length:Math.min(3,members.length)}, worker));
  return results.filter(Boolean);
}

/** A translational mode is only a candidate when its measured classification supports it. */
export function isGyrotropicCandidate(mode: Pick<ClassifiedTopologicalMode,
  "classificationStatus" | "nR" | "m" | "nZ" | "rotarySense" | "coreLocalizationEta" | "frequencyHz">): boolean {
  return mode.classificationStatus === "classified" && mode.nR === 0 && Math.abs(mode.m) === 1 &&
    (mode.nZ === null || mode.nZ === 0) && (mode.rotarySense === "cw" || mode.rotarySense === "ccw") &&
    Number.isFinite(mode.coreLocalizationEta) && mode.coreLocalizationEta > 0 &&
    Number.isFinite(mode.frequencyHz) && mode.frequencyHz > 0;
}

/** Do not choose a frequency when the measured translational candidate is ambiguous. */
export function gyrotropicCandidateFrequencyHz(modes: readonly ClassifiedTopologicalMode[],
  trust: "qualified" | "diagnostic" | "unavailable"): number | null {
  if (trust !== "qualified") return null;
  const candidates = modes.filter(isGyrotropicCandidate);
  return candidates.length === 1 ? candidates[0]!.frequencyHz : null;
}
