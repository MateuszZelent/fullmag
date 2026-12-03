use std::f64::consts::TAU;

use fullmag_engine::{
    AxisBoundary, CellSize, ExchangeLlgProblem, FdmBoundaryPolicy, FdmDemagBoundary, GridShape,
    LlgConfig, MaterialParameters, SolverSession, TimeIntegrator, MU0,
};
use rustfft::{num_complex::Complex, FftPlanner};

const CELLS: usize = 2048;
const DY_M: f64 = 1.25e-9;
const STEP_S: f64 = 0.125e-12;
const STEPS_PER_FRAME: usize = 80;
const FRAMES: usize = 41;
const MODES: usize = 41;
const FRAME_S: f64 = STEPS_PER_FRAME as f64 * STEP_S;

/// Fit the exact recurrence of a sampled, damped sinusoid. Allow the initial
/// phase and the decay to be determined by the trajectory.
fn frequency_ghz(trace: &[f64]) -> f64 {
    let (mut previous_norm, mut older_norm, mut cross) = (0.0, 0.0, 0.0);
    let (mut next_previous, mut next_older) = (0.0, 0.0);
    for values in trace.windows(3) {
        let (older, previous, next) = (values[0], values[1], values[2]);
        previous_norm += previous * previous;
        older_norm += older * older;
        cross += previous * older;
        next_previous += next * previous;
        next_older += next * older;
    }
    let determinant = previous_norm * older_norm - cross * cross;
    assert!(determinant > 0.0, "degenerate transverse mode trace");
    let a = (older_norm * next_previous - cross * next_older) / determinant;
    let b = (previous_norm * next_older - cross * next_previous) / determinant;
    let cosine = a / (2.0 * (-b).sqrt());
    assert!(cosine.abs() < 1.0, "non-oscillating fit: {a}, {b}");
    cosine.acos() / (TAU * FRAME_S * 1e9)
}

#[test]
fn gruszecki_figure_2a_centered_images_cpu_trajectory() {
    // Gruszecki et al. (2016), doi:10.1038/srep22367, Fig. 2a.
    // The finite-image trajectory uses a 2.56 µm periodic interval.
    let mut problem = ExchangeLlgProblem::new(
        GridShape::new(1, CELLS, 1).unwrap(),
        CellSize::new(100e-9, DY_M, 20e-9).unwrap(),
        MaterialParameters::new(194_000.0, 4e-12, 1e-4).unwrap(),
        LlgConfig::new(MU0 * 176e9, TimeIntegrator::RK4).unwrap(),
    );
    problem.terms.external_field = Some([0.0, 0.0, 1.0 / MU0]);
    problem.boundary_policy = FdmBoundaryPolicy {
        x: AxisBoundary::Periodic,
        y: AxisBoundary::Periodic,
        z: AxisBoundary::Open,
    };
    problem.set_demag_boundary(FdmDemagBoundary::PeriodicTruncatedImages {
        image_counts: [256, 24, 0],
    });

    let mut session = SolverSession::new(
        problem,
        (0..CELLS)
            .map(|index| {
                let y = (index as f64 + 0.5 - CELLS as f64 / 2.0) * DY_M;
                let mx = 1e-3 * (-0.5 * (y / 8e-9).powi(2)).exp();
                [mx, 0.0, (1.0 - mx * mx).sqrt()]
            })
            .collect(),
    )
    .unwrap();
    let fft = FftPlanner::<f64>::new().plan_fft_forward(CELLS);
    let mut spectrum = vec![Complex::default(); CELLS];
    let mut scratch = vec![Complex::default(); fft.get_inplace_scratch_len()];
    let mut traces = [[0.0; FRAMES]; MODES];
    for frame in 0..FRAMES {
        if frame > 0 {
            for _ in 0..STEPS_PER_FRAME {
                session.step(STEP_S).unwrap();
            }
        }
        for (value, cell) in spectrum.iter_mut().zip(session.magnetization()) {
            *value = Complex::new(cell[0], 0.0);
        }
        fft.process_with_scratch(&mut spectrum, &mut scratch);
        for (trace, value) in traces.iter_mut().zip(&spectrum) {
            trace[frame] = value.re;
        }
    }
    assert_eq!(
        session.step_count(),
        ((FRAMES - 1) * STEPS_PER_FRAME) as u64
    );
    assert!((session.time() - (FRAMES - 1) as f64 * FRAME_S).abs() < 1e-20);
    let frequencies: Vec<_> = traces.iter().map(|trace| frequency_ghz(trace)).collect();

    // Independent cell-averaged strip integrals with the same finite images
    // and RK4 clock give the uniform, two bracketing and highest compared modes.
    for (mode, expected) in [
        (0, 21.185_216_444_504),
        (7, 22.043_925_071_760),
        (8, 22.212_532_312_992),
        (40, 34.170_974_634_311),
    ] {
        let measured = frequencies[mode];
        assert!(
            (measured - expected).abs() < 5e-5,
            "mode {mode}: {measured:.12} GHz vs {expected:.12} GHz"
        );
    }
    println!(
        "GRUSZECKI_FIG2A_CPU {}",
        serde_json::json!({
            "mesh": [1, CELLS, 1],
            "cell_m": [100e-9, DY_M, 20e-9],
            "images_each_side": [256, 24, 0],
            "step_s": STEP_S,
            "sample_s": FRAME_S,
            "elapsed_s": session.time(),
            "steps": session.step_count(),
            "frequency_ghz": frequencies,
        })
    );
}
