// Measure the production FDM CPU Brown field, including lag-one correlations.
use fullmag_engine::{CellSize, ExchangeLlgProblem, GridShape, LlgConfig, MaterialParameters};

const CELLS: usize = 256;
const STEPS: usize = 256;
const ALPHA: f64 = 0.1;
const TEMPERATURE: f64 = 300.0;
const GAMMA: f64 = 2.211e5;
const MS: f64 = 8.0e5;
const WIDTH: f64 = 5.0e-9;
const DT: f64 = 1.0e-13;
const MEAN_LIMIT: f64 = 0.03;
const VARIANCE_LIMIT: f64 = 0.05;
const CORRELATION_LIMIT: f64 = 0.03;

#[derive(Clone, Copy, Default)]
struct Pair {
    n: usize,
    x: f64,
    y: f64,
    xx: f64,
    yy: f64,
    xy: f64,
}

impl Pair {
    fn add(&mut self, a: f64, b: f64) {
        assert!(a.is_finite() && b.is_finite());
        self.n += 1;
        self.x += a;
        self.y += b;
        self.xx += a * a;
        self.yy += b * b;
        self.xy += a * b;
    }

    fn correlation(self) -> f64 {
        let n = self.n as f64;
        let vx = self.xx - self.x * self.x / n;
        let vy = self.yy - self.y * self.y / n;
        assert!(vx > 0.0 && vy > 0.0, "zero sample variance");
        (self.xy - self.x * self.y / n) / (vx * vy).sqrt()
    }
}

#[test]
fn thermal_brown_fdt_and_correlations() {
    let mut dynamics = LlgConfig::default();
    dynamics.gyromagnetic_ratio = GAMMA;
    let mut problem = ExchangeLlgProblem::new(
        GridShape::new(CELLS, 1, 1).unwrap(),
        CellSize::new(WIDTH, WIDTH, WIDTH).unwrap(),
        MaterialParameters::new(MS, 1.3e-11, ALPHA).unwrap(),
        dynamics,
    );
    problem.temperature = TEMPERATURE;
    problem.thermal_dt = DT;
    problem.thermal_seed = 0x51a7e123456789ab;
    let mu0 = 4.0e-7 * std::f64::consts::PI;
    let sigma =
        (2.0 * ALPHA * 1.380649e-23 * TEMPERATURE / (GAMMA * mu0 * MS * WIDTH.powi(3) * DT)).sqrt();
    assert!(sigma.is_finite() && sigma > 0.0);
    let mut components = [Pair::default(); 3];
    let mut cross = [Pair::default(); 3];
    let mut lag = [Pair::default(); 3];
    let mut previous = vec![[0.0; 3]; CELLS];
    let mut field = vec![[0.0; 3]; CELLS];
    for step in 1..=STEPS {
        field.fill([0.0; 3]);
        problem.thermal_field_add_into_step(&mut field, step as u64);
        for (i, vector) in field.iter().enumerate() {
            let normalized = vector.map(|v| v / sigma);
            for axis in 0..3 {
                components[axis].add(normalized[axis], normalized[axis]);
                if step > 1 {
                    lag[axis].add(previous[i][axis], normalized[axis]);
                }
            }
            cross[0].add(normalized[0], normalized[1]);
            cross[1].add(normalized[0], normalized[2]);
            cross[2].add(normalized[1], normalized[2]);
            previous[i] = normalized;
        }
    }
    println!(
        "FDM CPU cells={CELLS} steps={STEPS} samples_per_axis={} sigma={sigma:.9e}",
        CELLS * STEPS
    );
    for (axis, name) in ["x", "y", "z"].iter().enumerate() {
        let p = components[axis];
        let n = p.n as f64;
        let mean = p.x / n;
        let variance = (p.xx - p.x * p.x / n) / (n - 1.0);
        let lag_r = lag[axis].correlation();
        let cross_r = cross[axis].correlation();
        println!("FDM CPU axis={name} mean/sigma={mean:+.7} variance/sigma2={variance:.7} lag1_r={lag_r:+.7}");
        println!(
            "FDM CPU components={} r={cross_r:+.7}",
            ["xy", "xz", "yz"][axis]
        );
        assert!(
            mean.abs() <= MEAN_LIMIT
                && (variance - 1.0).abs() <= VARIANCE_LIMIT
                && lag_r.abs() <= CORRELATION_LIMIT
                && cross_r.abs() <= CORRELATION_LIMIT,
            "Brown FDT or correlation gate failed"
        );
    }
}
