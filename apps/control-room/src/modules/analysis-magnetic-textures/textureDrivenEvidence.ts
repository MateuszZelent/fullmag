import type { TextureSupportWireV2 } from "@/kernel/api/apiTypes";
import { sha256HexSync } from "./magneticTexturesReportDownload";
import { readTextureSourceProof, sameTextureSourceProof, type TextureSourceProof } from "./textureSceneBinding";

type RecordValue = Record<string, unknown>;
export type DrivenPhasor = "exp_plus_i_omega_t" | "exp_minus_i_omega_t";
export type DrivenKind = "susceptibility" | "rf" | "frc";
export interface ProbePreview {
  readonly kind: "external_probe";
  readonly amplitudeT: number;
  readonly status: string;
  readonly sources: readonly { readonly role: string; readonly runId: string; readonly storeSha256: string }[];
  readonly samples: readonly { readonly frequencyHz: number; readonly dichroism: number; readonly real: unknown; readonly imag: unknown }[];
}
export interface SceneDrivenEvidence {
  readonly kind: DrivenKind;
  readonly producer: string;
  readonly measurementId: string;
  readonly sourceProof: TextureSourceProof;
  readonly objectId: string;
  readonly supportSha256: string;
  readonly phasor: DrivenPhasor;
  readonly parameters: Readonly<RecordValue>;
}
export type DrivenEvidence = ProbePreview | SceneDrivenEvidence;
export const MAX_DRIVEN_EVIDENCE_BYTES = 1024 * 1024;

function record(value: unknown): RecordValue {
  if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("Expected a JSON object.");
  return value as RecordValue;
}
function text(value: unknown, name: string): string {
  if (typeof value !== "string" || !value.trim() || value.length > 256) throw new Error(name + " is required.");
  return value.trim();
}
function finite(value: unknown): value is number { return typeof value === "number" && Number.isFinite(value); }
function numbers(value: unknown, name: string, min = 1): number[] {
  if (!Array.isArray(value) || value.length < min || value.length > 65536 || !value.every(finite))
    throw new Error(name + " must contain finite numbers.");
  return value as number[];
}
function shape(value: unknown, dimensions: readonly number[]): boolean {
  if (!dimensions.length) return finite(value);
  return Array.isArray(value) && value.length === dimensions[0] &&
    value.every(v => shape(v, dimensions.slice(1)));
}
function complex(value: unknown, dimensions: readonly number[], name: string): void {
  const c = record(value);
  if (!shape(c.real, dimensions) || !shape(c.imag, dimensions))
    throw new Error(name + " real and imaginary arrays must match the declared shape.");
}
function susceptibility(value: unknown, count: number): void {
  const c = record(value);
  if (!(shape(c.real,[count,2,2]) && shape(c.imag,[count,2,2])) &&
      !(shape(c.real,[count,3,3]) && shape(c.imag,[count,3,3])))
    throw new Error("Susceptibility real and imaginary arrays must have shape [N,2,2] or [N,3,3].");
}
function pairedDrives(response: RecordValue, phasor: DrivenPhasor): void {
  const drives = [record(response.drive_x), record(response.drive_y)];
  const frequencies = drives.map(d => positiveFrequencies(d.frequencies_hz));
  if (frequencies[0]!.length !== frequencies[1]!.length ||
      frequencies[0]!.some((f,i) => Math.abs(f-frequencies[1]![i]!) > Math.max(1e-3, Math.abs(f)*1e-12)))
    throw new Error("Paired drives must share a frequency grid.");
  for (const [i,d] of drives.entries()) {
    checkKeys(d, ["frequencies_hz","excitation_field_a_per_m","mean_magnetization_complex",
      "equilibrium_id","equilibrium_sha256","equilibrium_m0","phasor_convention","normalization"]);
    if (d.phasor_convention != null && d.phasor_convention !== phasor)
      throw new Error("Paired drive phasors must match the request.");
    const h = numbers(d.excitation_field_a_per_m,"excitation_field_a_per_m",3);
    if (h.length !== 3) throw new Error("Drive field must be a three-vector in A/m.");
    const m = record(d.mean_magnetization_complex);
    const n = frequencies[i]!.length;
    if (!(shape(m.real,[n,2]) && shape(m.imag,[n,2])) && !(shape(m.real,[n,3]) && shape(m.imag,[n,3])))
      throw new Error("Mean magnetization must have matching real and imaginary [N,2] or [N,3] arrays.");
  }
  const [x,y] = drives as [RecordValue,RecordValue];
  if ((x.normalization ?? "dimensionless_unit_m") !== "dimensionless_unit_m" ||
      (y.normalization ?? "dimensionless_unit_m") !== "dimensionless_unit_m")
    throw new Error("Paired drives require dimensionless unit magnetization.");
  const identityKeys = ["equilibrium_id","equilibrium_sha256","equilibrium_m0"];
  if (!identityKeys.some(k => x[k] != null && y[k] != null) ||
      identityKeys.some(k => (x[k] == null) !== (y[k] == null) ||
        (x[k] != null && JSON.stringify(x[k]) !== JSON.stringify(y[k]))))
    throw new Error("Paired drives require the same equilibrium identity or field.");
  const hx = numbers(x.excitation_field_a_per_m,"drive_x",3), hy = numbers(y.excitation_field_a_per_m,"drive_y",3);
  const scale = Math.hypot(hx[0]!,hx[1]!) * Math.hypot(hy[0]!,hy[1]!);
  if (!(scale > 0) || Math.abs(hx[0]!*hy[1]!-hx[1]!*hy[0]!) <= 1e-6*scale ||
      Math.abs(hx[2]!) > 1e-12*Math.hypot(...hx) || Math.abs(hy[2]!) > 1e-12*Math.hypot(...hy))
    throw new Error("Paired drives must be independent and in the xy plane.");
}
function positiveFrequencies(value: unknown, min = 1): number[] {
  const f = numbers(value, "frequencies_hz", min);
  if (f.some(x => x <= 0)) throw new Error("Frequencies must be positive in Hz.");
  return f;
}
function sha(value: unknown): string {
  if (typeof value !== "string" || !/^[a-f0-9]{64}$/.test(value)) throw new Error("A lowercase SHA-256 digest is required.");
  return value;
}
function checkKeys(value: RecordValue, allowed: readonly string[]): void {
  if (Object.keys(value).some(k => !allowed.includes(k))) throw new Error("Unexpected evidence parameter.");
}

/** Read the existing smoke report without treating independent runs as the active scene. */
function readProbe(root: RecordValue): ProbePreview {
  const amplitude = root.drive_amplitude_B_T;
  if (!finite(amplitude) || amplitude <= 0) throw new Error("Invalid probe drive amplitude in T.");
  const source = record(root.sources);
  const sources = ["control", "drive_x", "drive_y"].map(role => {
    const s = record(source[role]);
    return {role, runId:text(s.output_run_id, "Probe output run ID"), storeSha256:sha(s.store_sha256)};
  });
  if (new Set(sources.map(s => s.runId)).size !== 3) throw new Error("Probe runs must have distinct identities.");
  const status = text(root.status, "Probe status");
  if (status !== "diagnostic_only" && status !== "no_qualified_frequencies")
    throw new Error("The probe report is not a completed diagnostic measurement.");
  const m = record(root.measurement);
  if (m.phasor !== "exp_plus_i_omega_t" || m.susceptibility !== "M/H dimensionless SI")
    throw new Error("Unsupported probe phasor or susceptibility units.");
  if (!Array.isArray(m.accepted)) throw new Error("Probe accepted frequencies are missing.");
  const samples = m.accepted.map(item => {
    const p = record(item);
    if (!finite(p.frequency_hz) || p.frequency_hz <= 0 || !finite(p.dichroism) ||
        !shape(p.chi_real,[2,2]) || !shape(p.chi_imag,[2,2]))
      throw new Error("Invalid probe frequency or susceptibility.");
    return {frequencyHz:p.frequency_hz, dichroism:p.dichroism, real:p.chi_real, imag:p.chi_imag};
  });
  if (status === "diagnostic_only" && !samples.length) throw new Error("Probe has no qualified frequencies.");
  return {kind:"external_probe", amplitudeT:amplitude, status, sources, samples};
}

/**
 * Scene evidence is an operator-supplied export with an explicit source proof.
 * Matching a proof establishes scope, while the worker validates the measurements
 * and, for Floquet, the orbit certificates and physics provenance.
 */
export function readDrivenEvidence(value: unknown): DrivenEvidence {
  const root = record(value);
  if (root.schema === "fullmag.magnetic_driven_smoke_measurement.v1") return readProbe(root);
  if (root.schema !== "fullmag.texture_driven_evidence.v1") throw new Error("Unsupported driven evidence schema.");
  const provenance = record(root.provenance);
  const proof = readTextureSourceProof(provenance.source_proof);
  if (!proof) throw new Error("Scene evidence requires a complete source_proof.");
  const objectId = text(provenance.object_id, "Object ID");
  const supportSha256 = sha(provenance.support_sha256);
  const producer = text(provenance.producer, "Evidence producer");
  const measurementId = text(provenance.measurement_id, "Measurement ID");
  const phasor = root.phasor_convention;
  if (phasor !== "exp_plus_i_omega_t" && phasor !== "exp_minus_i_omega_t")
    throw new Error("Select an explicit phasor convention.");
  const kind = root.kind;
  if (kind !== "susceptibility" && kind !== "rf" && kind !== "frc") throw new Error("Unsupported measurement kind.");
  const p = record(root.parameters);
  if (kind === "susceptibility") {
    checkKeys(p, ["driven_response", "susceptibility_tensor", "frequencies_hz"]);
    if (p.driven_response != null) {
      if (p.susceptibility_tensor != null || p.frequencies_hz != null)
        throw new Error("Choose one susceptibility representation.");
      const d = record(p.driven_response);
      checkKeys(d, ["frequencies_hz","susceptibility_tensor","drive_x","drive_y"]);
      if (d.susceptibility_tensor != null) {
        if (d.drive_x != null || d.drive_y != null) throw new Error("Choose a tensor or paired drives.");
        const f = positiveFrequencies(d.frequencies_hz);
        susceptibility(d.susceptibility_tensor, f.length);
      } else {
        if (d.frequencies_hz != null) throw new Error("Paired drives carry their own frequencies.");
        pairedDrives(d, phasor);
      }
    } else {
      const f = positiveFrequencies(p.frequencies_hz);
      susceptibility(p.susceptibility_tensor, f.length);
    }
  } else if (kind === "rf") {
    checkKeys(p, ["equilibrium", "x_coords_m", "y_coords_m", "active_mask", "modes", "rf_diagnostics"]);
    const x = numbers(p.x_coords_m, "x_coords_m", 2), y = numbers(p.y_coords_m, "y_coords_m", 2);
    if (x.some((v,i) => i > 0 && v <= x[i-1]!) || y.some((v,i) => i > 0 && v <= y[i-1]!))
      throw new Error("Spatial coordinates must be strictly increasing in m.");
    if (!shape(p.equilibrium, [y.length,x.length,3])) throw new Error("Equilibrium must have shape [y,x,3].");
    if (p.active_mask != null && (!Array.isArray(p.active_mask) || p.active_mask.length !== y.length ||
        !p.active_mask.every(row => Array.isArray(row) && row.length === x.length && row.every(v => typeof v === "boolean"))))
      throw new Error("active_mask must be a boolean [y,x] array.");
    if (!Array.isArray(p.modes) || !p.modes.length) throw new Error("Measured spatial modes are required.");
    const ids = new Set<string>();
    for (const raw of p.modes) {
      const mode = record(raw), id = text(mode.mode_id, "Mode ID");
      checkKeys(mode, ["mode_id","frequency_hz","source_kind","real","imag"]);
      if (ids.has(id) || !finite(mode.frequency_hz) || mode.frequency_hz <= 0 ||
          !["modal_eigen","driven_response","spatial_fft","phase_reconstruction"].includes(String(mode.source_kind)))
        throw new Error("Invalid or duplicate measured mode.");
      ids.add(id);
      complex(mode, [y.length,x.length,3], "Mode " + id);
    }
    const diagnostics = record(p.rf_diagnostics);
    if (!Object.keys(diagnostics).length || Object.keys(diagnostics).some(id => !ids.has(id)))
      throw new Error("RF diagnostics must reference measured mode IDs.");
    for (const raw of Object.values(diagnostics)) {
      const d = record(raw);
      checkKeys(d, ["alpha","imaginary_frequency_hz","q_top","modal_energy_scale_j","weights","antenna_profile"]);
      for (const key of ["alpha","imaginary_frequency_hz","q_top","modal_energy_scale_j"])
        if (d[key] != null && !finite(d[key])) throw new Error("RF settings must be finite.");
      if (d.alpha != null && (d.alpha as number) < 0 || d.modal_energy_scale_j != null && (d.modal_energy_scale_j as number) <= 0)
        throw new Error("Invalid damping or modal energy scale.");
      if (d.weights != null && !finite(d.weights) && !shape(d.weights,[y.length,x.length]))
        throw new Error("RF weights must be a scalar or [y,x] array.");
      if (d.antenna_profile != null) complex(d.antenna_profile,[y.length,x.length,3],"antenna_profile");
    }
  } else {
    checkKeys(p, ["driven_frc"]);
    const f = record(p.driven_frc);
    checkKeys(f, ["frequencies_hz","power_p","power_definition","floquet_artifact","orbit_identity"]);
    const freq = positiveFrequencies(f.frequencies_hz, 5), power = numbers(f.power_p,"power_p",5);
    if (power.length !== freq.length || power.some(v => v < 0)) throw new Error("FRC power must be nonnegative and match the frequency grid.");
    text(f.power_definition,"Power definition");
    if ((f.floquet_artifact == null) !== (f.orbit_identity == null))
      throw new Error("Floquet data and orbit identity must be supplied together.");
    if (f.floquet_artifact != null) {
      const artifact = record(f.floquet_artifact), orbit = record(f.orbit_identity);
      const manifest = record(artifact.manifest);
      sha(manifest.source_physics_sha256); sha(orbit.source_orbit_manifest_sha256);
      if (manifest.source_orbit_kind !== "driven_frc" ||
          manifest.source_orbit_manifest_sha256 !== orbit.source_orbit_manifest_sha256 ||
          !Array.isArray(artifact.spectra) || !artifact.spectra.length || !Array.isArray(orbit.points) || !orbit.points.length)
        throw new Error("Floquet artifact and orbit identity do not match.");
    }
  }
  return {kind, producer, measurementId, sourceProof:proof, objectId, supportSha256, phasor, parameters:p};
}

export interface DrivenSourceBinding {
  readonly proof: TextureSourceProof;
  readonly objectId: string;
  readonly supportSha256: string;
}
/** Bind the selected object and physical plane as well as the source identity. */
export function drivenSupportSha256(support: TextureSupportWireV2, requested: Readonly<Record<string,unknown>> | null): string {
  const canonical = (v: unknown): unknown => Array.isArray(v) ? v.map(canonical) :
    v && typeof v === "object" ? Object.fromEntries(Object.entries(v).sort(([a],[b]) => a.localeCompare(b))
      .map(([k,item]) => [k,canonical(item)])) : v;
  return sha256HexSync(new TextEncoder().encode(JSON.stringify(canonical([support,requested]))));
}

export function drivenJob(evidence: DrivenEvidence, current: DrivenSourceBinding | null) {
  if (evidence.kind === "external_probe")
    throw new Error("External probe runs have no verified binding to the active scene.");
  if (!current || !sameTextureSourceProof(evidence.sourceProof, current.proof) ||
      evidence.objectId !== current.objectId || evidence.supportSha256 !== current.supportSha256)
    throw new Error("Evidence source, object or physical support does not match the selected scene result.");
  const operation = evidence.kind === "frc" ? "bicoherence_3ms" as const : "classify_modes" as const;
  const parameters: Readonly<Record<string,unknown>> = evidence.kind === "frc"
    ? {...evidence.parameters, compute_bicoherence:false} : evidence.parameters;
  return {operation, parameters, phasor:evidence.phasor, expectedSourceProof:evidence.sourceProof};
}
