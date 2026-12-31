import type { ThreeMagnonBicoherenceResourceV2 } from "@/kernel/api/apiTypes";

type Channel = ThreeMagnonBicoherenceResourceV2["detected_channels"][number];

/** Display the evidence reported by the measurement without inferring an interaction. */
export function classifyThreeMagnonChannel(channel: Channel) {
  if (channel.channel_kind === "driven_harmonic_artifact") return "commonDriveRejectedChannels";
  if (channel.channel_kind === "phase_coupled_candidate" && channel.confirmed_3ms === false) {
    return "phaseCoupledCandidates";
  }
  // Verified periodic channels use Bloch momentum and have no azimuthal rule.
  if (channel.channel_kind === "spontaneous_3ms_candidate" && channel.confirmed_3ms === true &&
      (channel.angular_momentum_conserved === true || channel.angular_momentum_conserved === null)) {
    return "selectionRuleCandidates";
  }
  return "unverifiedCandidates";
}

export function threeMagnonChannelLabel(channel: Channel): string {
  switch (classifyThreeMagnonChannel(channel)) {
    case "selectionRuleCandidates": return "Selection-rule candidate";
    case "commonDriveRejectedChannels": return "Drive harmonic rejected";
    case "phaseCoupledCandidates": return "Phase-coupled candidate";
    case "unverifiedCandidates": return "Unverified candidate";
  }
}
