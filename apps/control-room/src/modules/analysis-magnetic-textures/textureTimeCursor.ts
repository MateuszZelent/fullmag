/** Return the nearest recorded physical time, ignoring invalid samples. */
export function nearestTextureTimeIndex(times: readonly number[], timeS: number): number | null {
  if (!Number.isFinite(timeS)) return null;
  let index: number | null = null;
  let distance = Infinity;
  for (let i = 0; i < times.length; i++) {
    const t = times[i];
    if (t == null || !Number.isFinite(t)) continue;
    const d = Math.abs(t - timeS);
    if (d < distance) {
      index = i;
      distance = d;
    }
  }
  return index;
}

/** Resolve a global frame to a measured sample of the focused track. */
export function resolveTextureSampleIndex(
  points: readonly { readonly sampleIndex: number }[], requested: number, direction = 0,
): number | null {
  if (!Number.isFinite(requested) || !points.length) return null;
  let nearest: number | null = null;
  let directional: number | null = null;
  for (const {sampleIndex: index} of points) {
    if (!Number.isSafeInteger(index) || index < 0) continue;
    if (nearest === null || Math.abs(index - requested) < Math.abs(nearest - requested) ||
        (Math.abs(index - requested) === Math.abs(nearest - requested) && index < nearest)) nearest = index;
    if (direction > 0 && index >= requested && (directional === null || index < directional)) directional = index;
    if (direction < 0 && index <= requested && (directional === null || index > directional)) directional = index;
  }
  return directional ?? nearest;
}

/** Find the largest recorded global sample index without passing samples as arguments. */
export function maxTextureSampleIndex(
  tracks: readonly { readonly points: readonly { readonly sampleIndex: number }[] }[],
): number {
  let maximum = 0;
  for (const track of tracks) {
    for (const point of track.points) {
      if (Number.isSafeInteger(point.sampleIndex) && point.sampleIndex > maximum) maximum = point.sampleIndex;
    }
  }
  return maximum;
}
