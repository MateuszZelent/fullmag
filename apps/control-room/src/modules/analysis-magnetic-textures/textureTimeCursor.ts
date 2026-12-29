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
