import type { ComplexModeSlice2D } from "@/shared/domain/analysis/modeDiagnostics";
import type { EquilibriumSlice2D } from "@/shared/domain/analysis/topologicalModes";
import type { TextureTrackSampleWireV2, TopologicalModeRecordWireV2, ThreeMagnonBicoherenceResourceV2 } from "@/kernel/api/apiTypes";
import type { ClassifiedTopologicalMode, CylindricalRadialProfile } from "@/shared/domain/analysis/topologicalModes";
import type { PhasorConvention } from "@/shared/domain/analysis/phasorConventionAdapter";
import type { MagneticTextureTrackSeries } from "./magneticTexturesTypes";

/** Convert authoritative samples without filling missing measurements. */
export function textureWireToTracks(samples: readonly TextureTrackSampleWireV2[],
    metadata: readonly { readonly track_id: string; readonly object_id: string; readonly dominant_class: string }[] = []): readonly MagneticTextureTrackSeries[] {
  const times = [...new Set(samples.map(s => s.time_s))].sort((a,b) => a-b);
  const index = new Map(times.map((time,i) => [time,i]));
  const groups = new Map<string, TextureTrackSampleWireV2[]>();
  for (const sample of samples) {
    const group = groups.get(sample.track_id) ?? [];
    group.push(sample);
    groups.set(sample.track_id, group);
  }
  return [...groups].map(([trackId, group]) => ({
    trackId, label: trackId, objectId: metadata.find(m => m.track_id === trackId)?.object_id ?? "",
    textureClass: metadata.find(m => m.track_id === trackId)?.dominant_class ?? "Unresolved",
    points: group.sort((a,b) => a.time_s-b.time_s).map(s => ({
      sequence:s.sequence ?? null, sampleIndex: index.get(s.time_s) ?? 0, frameId: s.frame_id, trackId, segmentId: s.segment_id,
      timeS: s.time_s, xM: s.wrapped_m?.[0] ?? null, yM: s.wrapped_m?.[1] ?? null,
      unwrappedXM: s.unwrapped_m?.[0] ?? null, unwrappedYM: s.unwrapped_m?.[1] ?? null,
      imageShift: s.image_shift ?? [0,0], vxMS: s.velocity_m_s?.[0] ?? null, vyMS: s.velocity_m_s?.[1] ?? null,
      qLocal: s.q_local ?? null, polarity: s.polarity ?? null, circulation: null, helicityRad: null,
      radiusM: s.radius_m ?? null, semiAxesM: null, orientationRad: null, circularity: null,
      wallWidthM: null, energyJ: null, qualityCode: s.quality_code ?? "not_identifiable",
    })),
  }));
}

/** Map only the server's classified modes and measured radial profiles. */
export function modeWireToView(m: TopologicalModeRecordWireV2, phasorConvention: PhasorConvention): ClassifiedTopologicalMode {
  const profile: CylindricalRadialProfile = {
    m: m.m, radiiM: Float64Array.from(m.radial_profile?.r_m ?? []),
    re: Float64Array.from(m.radial_profile?.c_re ?? []), im: Float64Array.from(m.radial_profile?.c_im ?? []),
    abs: Float64Array.from(m.radial_profile?.c_abs ?? []),
  };
  const top = m.top_harmonics.map(h => ({...h, energy: NaN}));
  const rf = m.rf_coupling;
  return { sourceKind: m.source_kind ?? null, modeId: m.mode_id, frequencyHz: m.frequency_hz, nR: m.n_r, m: m.m, mRaw: m.m,
    mLabPlus: m.m_lab_plus ?? null, mLabMinus: m.m_lab_minus ?? null, nZ: m.n_z,
    rotarySense: m.rotary_sense, purity: m.purity, rotaryAsymmetry: m.rotary_asymmetry,
    classificationConfidence: m.classification_confidence, classificationStatus: m.classification_status,
    coreLocalizationEta: m.core_localization_eta, harmonics: top, topHarmonics: top,
    radialNodesM: m.radial_nodes_m, dominantProfile: profile, profilesByM: profile.radiiM.length ? [profile] : [],
    capturedEnergyFraction: NaN, phasorConvention,
    rfCoupling: { etaX: rf?.eta_x ?? NaN, etaY: rf?.eta_y ?? NaN, etaZ: rf?.eta_z ?? NaN,
      etaPlus: rf?.eta_plus ?? NaN, etaMinus: rf?.eta_minus ?? NaN },
  };
}

/** Build display slices from the same measured arrays submitted to the classifier. */
export function measuredModeSlices(parameters: Readonly<Record<string, unknown>>): {
  equilibrium: EquilibriumSlice2D | null;
  slices: Readonly<Record<string, ComplexModeSlice2D>>;
} {
  const x = parameters.x_coords_m, y = parameters.y_coords_m, eq = parameters.equilibrium, modes = parameters.modes;
  const empty = {equilibrium:null, slices:{}};
  const axis = (v: unknown): number[] | null => {
    if (!Array.isArray(v) || v.length < 2 || !v.every(n=>typeof n === "number" && Number.isFinite(n))) return null;
    const dx = v[1] - v[0];
    if (!(dx > 0) || v.some((n,i)=>i > 0 && Math.abs((n-v[i-1])-dx) > dx*1e-6)) return null;
    return v as number[];
  };
  const xs = axis(x), ys = axis(y);
  if (!xs || !ys || !Array.isArray(eq) || !Array.isArray(modes)) return empty;
  const nx = xs.length, ny = ys.length, dx = xs[1]! - xs[0]!, dy = ys[1]! - ys[0]!;
  const component = (field: unknown, c: number): Float64Array | null => {
    if (!Array.isArray(field) || field.length !== ny) return null;
    const values: number[] = [];
    for (const row of field) {
      if (!Array.isArray(row) || row.length !== nx) return null;
      for (const point of row) {
        if (!Array.isArray(point) || point.length !== 3 || !point.every(n=>typeof n === "number" && Number.isFinite(n))) return null;
        values.push(point[c] as number);
      }
    }
    return Float64Array.from(values);
  };
  const mx = component(eq,0), my = component(eq,1), mz = component(eq,2);
  if (!mx || !my || !mz) return empty;
  const bounds = {xMinM:xs[0]! - dx/2, xMaxM:xs[nx-1]! + dx/2, yMinM:ys[0]! - dy/2, yMaxM:ys[ny-1]! + dy/2};
  const occupancyMask = Uint8Array.from(mx, (v,i)=>Math.hypot(v,my[i]!,mz[i]!) > 0 ? 1 : 0);
  const equilibrium: EquilibriumSlice2D = {nx,ny,...bounds,mx,my,mz,occupancyMask};
  const slices: Record<string, ComplexModeSlice2D> = {};
  for (const mode of modes) {
    if (!mode || typeof mode !== "object" || typeof mode.mode_id !== "string") continue;
    const rx=component(mode.real,0), ry=component(mode.real,1), rz=component(mode.real,2);
    const ix=component(mode.imag,0), iy=component(mode.imag,1), iz=component(mode.imag,2);
    if (!rx || !ry || !rz || !ix || !iy || !iz) continue;
    slices[mode.mode_id] = {plane:"xy",sliceCoordinate:0,sliceFraction:0.5,nu:nx,nv:ny,
      uMin:bounds.xMinM,uMax:bounds.xMaxM,vMin:bounds.yMinM,vMax:bounds.yMaxM,occupancyMask,
      vector:{reX:rx,imX:ix,reY:ry,imY:iy,reZ:rz,imZ:iz}};
  }
  return {equilibrium,slices};
}

/** Bicoherence and selection rules identify candidates, not a proven interaction. */
export function threeMagnonChannelLabel(
  channel: ThreeMagnonBicoherenceResourceV2["detected_channels"][number],
): string {
  if (channel.channel_kind === "driven_harmonic_artifact") return "Drive harmonic rejected";
  if (channel.channel_kind === "spontaneous_3ms_candidate" && channel.confirmed_3ms &&
      channel.angular_momentum_conserved === true) return "Selection-rule candidate";
  if (channel.channel_kind === "phase_coupled_candidate") return "Phase-coupled candidate";
  return "Unverified candidate";
}
