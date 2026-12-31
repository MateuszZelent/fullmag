// Match the sampled axes of trajectory_mode_projection.rs. This label is
// informational only: the complex field already carries the spatial phase.
export function dispersionDirection(k: readonly number[], angleDeg: number, ny: number): string {
  let [x, y] = k;
  if (k.length === 1) {
    const angle = angleDeg * Math.PI / 180;
    const sin = Math.sin(angle);
    const cos = Math.cos(angle);
    if (ny === 1 || Math.abs(sin) < 1e-5) y = 0;
    else if (Math.abs(cos) < 1e-5) [x, y] = [0, x];
    else [x, y] = [x * cos, x * sin];
  }
  if (x === 0 && y === 0) return "k = 0";
  if (y === 0) return x > 0 ? "k · +X" : "k · −X";
  if (x === 0) return y > 0 ? "k · +Y" : "k · −Y";
  const degrees = Math.atan2(y, x) * 180 / Math.PI;
  return `k · ${Number(degrees.toFixed(1))}°`;
}
