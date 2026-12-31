//! Single signed spatial Fourier component of a temporal FFT field.
//! See docs/physics/1090, eq-target-fdm-single-k.

use super::{ApiError, Complex, PI, TrajectoryOperation, TrajectoryPipelineSpec};

pub(super) fn validate_selection(spec: &TrajectoryPipelineSpec) -> Result<(), ApiError> {
    let Some(k) = &spec.mode_wavevector_rad_per_m else {
        return Ok(());
    };
    if !matches!(spec.operation, TrajectoryOperation::TemporalFft)
        || !spec.focus_frequency_hz.is_some_and(|f| f.is_finite() && f > 0.0)
        || !spec.focus_frequencies_hz.is_empty()
        || !matches!(k.len(), 1 | 2)
        || k.iter().any(|v| !v.is_finite())
    {
        return Err(ApiError::bad_request(
            "Mode isolation requires temporal_fft, one positive focus_frequency_hz and [k] or [kx, ky] in rad/m",
        ));
    }
    Ok(())
}

pub(super) fn project_spatial_mode(
    spec: &TrajectoryPipelineSpec,
    [nx, ny, nz]: [usize; 3],
    [dx, dy, _]: [f64; 3],
    active: Option<&[u8]>,
    channels: usize,
    re: &mut [f64],
    im: &mut [f64],
) -> Result<(), ApiError> {
    let Some(k) = &spec.mode_wavevector_rad_per_m else {
        return Ok(());
    };
    let cells = nx.saturating_mul(ny).saturating_mul(nz);
    if cells == 0 || channels == 0 || cells.checked_mul(channels) != Some(re.len())
        || im.len() != re.len() || active.is_some_and(|m| m.len() != cells)
        || !dx.is_finite() || dx <= 0.0 || !dy.is_finite() || dy <= 0.0
    {
        return Err(ApiError::bad_request("Invalid regular grid for mode isolation"));
    }
    let angle = spec.axis_angle_deg.unwrap_or(0.0).to_radians();
    let (sin, cos) = angle.sin_cos();
    // Match the native line FFT. Reversing an axis uses the signed k bin.
    // A plane or an oblique cut projects over XY, independently for each z.
    let (kx, ky, width, height) = match k.as_slice() {
        &[kx, ky] if nx > 1 && ny > 1 => (kx, ky, nx, ny),
        &[q] if nx > 1 && (ny == 1 || sin.abs() < 1e-5) => (q, 0.0, nx, 1),
        &[q] if ny > 1 && cos.abs() < 1e-5 => (0.0, q, 1, ny),
        &[q] if nx > 1 && ny > 1 => (q * cos, q * sin, nx, ny),
        _ => return Err(ApiError::bad_request("Wavevector does not match the sampled axes")),
    };
    let factor = |step: f64, n: usize| -> Result<Vec<Complex<f64>>, ApiError> {
        if !step.is_finite() || step.abs() > PI * (1.0 + 1e-10) {
            return Err(ApiError::bad_request("Wavevector exceeds the spatial Nyquist limit"));
        }
        Ok((0..n).map(|i| Complex::from_polar(1.0, step * i as f64)).collect())
    };
    let fx = factor(kx * dx, width)?;
    let fy = factor(ky * dy, height)?;
    let mut sum = vec![Complex::new(0.0, 0.0); channels];
    // U(f) uses -omega*t, whereas S(k,f) uses +omega*t - k*r.
    // Project U with +k*r, then synthesize with -k*r. No second taper.
    for z in 0..nz {
        for y in (0..ny).step_by(height) {
            for x in (0..nx).step_by(width) {
                let origin = (z * ny + y) * nx + x;
                let samples = (0..width * height).map(|p| {
                    let (i, j) = (p % width, p / width);
                    (origin + j * nx + i, fx[i] * fy[j])
                });
                sum.fill(Complex::new(0.0, 0.0));
                let mut count = 0usize;
                for (cell, phase) in samples.clone() {
                    if active.is_some_and(|m| m[cell] == 0) {
                        continue;
                    }
                    count += 1;
                    for (ch, acc) in sum.iter_mut().enumerate() {
                        let i = cell * channels + ch;
                        *acc += Complex::new(re[i], im[i]) * phase;
                    }
                }
                for (cell, phase) in samples {
                    let scale = if count > 0 && active.is_none_or(|m| m[cell] != 0) {
                        phase.conj() / count as f64
                    } else {
                        Complex::new(0.0, 0.0)
                    };
                    for (ch, acc) in sum.iter().enumerate() {
                        let i = cell * channels + ch;
                        let v = *acc * scale;
                        re[i] = v.re;
                        im[i] = v.im;
                    }
                }
            }
        }
    }
    Ok(())
}
