import { computeTransverseTangentBasis } from "./trajectoryPostprocessingApi";

export class InvalidModeChannels extends Error {}

type ModeAxis = readonly [number, number, number];

export function modeChannelAxes(names: readonly string[], direction?: ModeAxis | null): ModeAxis[] {
  const channels = names.map((value) => {
    switch (typeof value === "string" ? value.toLowerCase() : "") {
      case "x": case "mx": return "x";
      case "y": case "my": return "y";
      case "z": case "mz": return "z";
      case "e1": case "transverse_1": return "e1";
      case "e2": case "transverse_2": return "e2";
      default: throw new InvalidModeChannels("The recorded mode has no known component.");
    }
  });
  if (!channels.length || new Set(channels).size !== channels.length) {
    throw new InvalidModeChannels("The mode channels must be distinct.");
  }
  if (channels.some((name) => name === "e1" || name === "e2")) {
    if (!direction || direction.length !== 3 || !direction.every(Number.isFinite) ||
        Math.abs(Math.hypot(...direction) - 1) > 1e-6) {
      throw new InvalidModeChannels("A transverse mode requires its recorded unit magnetization direction.");
    }
    const basis = computeTransverseTangentBasis(direction, true);
    return channels.map((name) => {
      if (name === "e1" || name === "e2") return basis[name];
      throw new InvalidModeChannels("The mode mixes transverse and Cartesian channels.");
    });
  }
  return channels.map((name): ModeAxis => name === "x" ? [1, 0, 0] : name === "y" ? [0, 1, 0] : [0, 0, 1]);
}
