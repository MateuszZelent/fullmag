// Normalized analytic mode shapes for the public website.
// Time is scaled for playback, not a predicted eigenfrequency.
const FullMagFieldModel = (() => {
  const diskRadius = 1.07;
  const orbitRadius = 0.2;
  const vortexCoreRadius = 0.22;
  const skyrmionRadius = 0.8;
  const orbitPeriod = 4000;
  const waveAngularRate = 0.0025;

  function advancePhase(texture, phase, elapsedMs) {
    const angularRate =
      texture === "wave" ? waveAngularRate : (2 * Math.PI) / orbitPeriod;
    return (phase + angularRate * elapsedMs) % (2 * Math.PI);
  }

  // Undamped Thiele equation with U(R) = κ|R|²/2:
  // G × dR/dt = κR. The signed gyrovector is opposite to the
  // topological charge, so these two textures gyrate in opposite senses.
  // See Chen et al., Phys. Rev. B 85, 180406(R) (2012), Eq. (1).
  function corePosition(texture, phase) {
    const sense = texture === "vortex" ? 1 : -1;
    return {
      x: orbitRadius * Math.cos(phase),
      y: sense * orbitRadius * Math.sin(phase),
    };
  }

  function vortexMagnetization(x, y, core) {
    // Two-vortex direction w(z) = i(z-s)(1-conj(s)z), with z and s
    // measured in units of disk radius. At |z|=1 the direction is tangent
    // to the disk edge even when the core is displaced from its center.
    const u = x / diskRadius;
    const v = y / diskRadius;
    const sx = core.x / diskRadius;
    const sy = core.y / diskRadius;
    const dx = u - sx;
    const dy = v - sy;
    const imageReal = 1 - sx * u - sy * v;
    const imageImag = sy * u - sx * v;
    const real = dx * imageReal - dy * imageImag;
    const imag = dx * imageImag + dy * imageReal;
    const length = Math.hypot(real, imag);

    // Smooth, compact positive-polarity core; unit norm everywhere.
    const distance = Math.hypot(x - core.x, y - core.y);
    const profile = Math.max(0, 1 - (distance / vortexCoreRadius) ** 2);
    const mz = profile ** 2;
    const planar = Math.sqrt(Math.max(0, 1 - mz * mz));
    if (length === 0) return [0, 0, 1];
    return [(-imag / length) * planar, (real / length) * planar, mz];
  }

  function magnetization(texture, x, y, phase) {
    if (texture === "wave") {
      const angle = 6.7 * x - phase;
      const transverse = 0.84 * Math.sin(angle);
      const vertical = 0.84 * Math.cos(angle);
      return [Math.sqrt(1 - 0.84 ** 2), transverse, vertical];
    }

    const core = corePosition(texture, phase);
    if (texture === "vortex") return vortexMagnetization(x, y, core);

    // Translated radial Néel skyrmion, with its compact profile entirely
    // inside the disk during the orbit and uniform +z background.
    const dx = x - core.x;
    const dy = y - core.y;
    const radius = Math.hypot(dx, dy);
    const azimuth = Math.atan2(dy, dx);
    const polar = Math.PI * Math.max(0, 1 - radius / skyrmionRadius);
    const planar = Math.sin(polar);
    return [
      Math.cos(azimuth) * planar,
      Math.sin(azimuth) * planar,
      Math.cos(polar),
    ];
  }

  return {
    diskRadius,
    orbitRadius,
    orbitPeriod,
    advancePhase,
    corePosition,
    magnetization,
  };
})();
