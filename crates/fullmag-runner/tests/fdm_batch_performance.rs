#![cfg(feature = "cuda")]

// Compare CPU reference, CUDA single-step and CUDA batch on the same trajectory.
use fullmag_engine::{
    CellSize, DemagKernelSpectra, EffectiveFieldTerms, EvaluationRequest, ExchangeLlgProblem,
    ExchangeLlgState, ExchangeLlgStateSoA, FftWorkspace, GridShape, IntegratorBuffers, LlgConfig,
    MaterialParameters, TimeIntegrator,
};
use fullmag_fdm_sys as ffi;
use std::ffi::CStr;
use std::mem::{size_of, MaybeUninit};
use std::ptr;
use std::time::Instant;

const PAIRS: usize = 5;
const MAX_BATCH: usize = 16;
// Binary-exact so the physical endpoint cannot move by one ULP at the floor.
const DT: f64 = 8.881_784_197_001_252e-16; // 2^-50 s
const WIDTH: f64 = 5e-9;
const GAMMA: f64 = 2.211e5;
const MS: f64 = 8e5;
const EXTERNAL: [f64; 3] = [0.0, 2e5, 1e4];
const GPU_BUDGET: u64 = 1024 * 1024 * 1024;

fn initial_state(side: usize) -> Vec<[f64; 3]> {
    (0..side * side)
        .map(|i| {
            let x = (i % side) as f64 / side as f64;
            let y = (i / side) as f64 / side as f64;
            let my = 0.1 * (std::f64::consts::TAU * x).sin();
            let mz = 0.05 * (std::f64::consts::TAU * y).cos();
            [(1.0 - my * my - mz * mz).sqrt(), my, mz]
        })
        .collect()
}

struct Cpu {
    problem: ExchangeLlgProblem,
    state: ExchangeLlgStateSoA,
    workspace: FftWorkspace,
    buffers: IntegratorBuffers,
    steps: u64,
}

impl Cpu {
    fn step(&mut self) {
        let report = self
            .problem
            .step_soa_with_buffers_evaluation(
                &mut self.state,
                DT,
                &mut self.workspace,
                &mut self.buffers,
                EvaluationRequest::Minimal,
            )
            .unwrap();
        assert!(!report.step_rejected);
        assert_eq!(report.dt_used, DT);
        self.steps += 1;
    }
}

fn cpu_session(initial: &[[f64; 3]], work: Workload) -> Cpu {
    let mut dynamics = LlgConfig::default();
    dynamics.gyromagnetic_ratio = GAMMA;
    dynamics.integrator = work.cpu_integrator;
    dynamics.adaptive_enabled = true;
    dynamics.adaptive.max_error = 1e-6;
    dynamics.adaptive.dt_min = DT;
    dynamics.adaptive.dt_max = DT;
    dynamics.adaptive.headroom = 0.9;
    dynamics.adaptive.growth_limit = 2.0;
    dynamics.adaptive.shrink_limit = 0.2;
    let terms = EffectiveFieldTerms {
        exchange: true,
        demag: work.demag,
        external_field: Some(EXTERNAL),
        ..Default::default()
    };
    let problem = ExchangeLlgProblem::with_terms(
        GridShape::new(work.side, work.side, 1).unwrap(),
        CellSize::new(WIDTH, WIDTH, WIDTH).unwrap(),
        MaterialParameters::new(MS, 1.3e-11, 0.1).unwrap(),
        dynamics,
        terms,
    );
    let state = ExchangeLlgState::new(problem.grid, initial.to_vec())
        .unwrap()
        .to_soa();
    let workspace = problem.try_create_workspace().unwrap();
    let buffers = problem.create_integrator_buffers();
    Cpu {
        problem,
        state,
        workspace,
        buffers,
        steps: 0,
    }
}

// Initialize the enum fields before constructing the zero-filled C descriptor.
fn base_plan(work: Workload) -> ffi::fullmag_fdm_plan_desc {
    let mut raw = MaybeUninit::<ffi::fullmag_fdm_plan_desc>::zeroed();
    unsafe {
        let p = raw.as_mut_ptr();
        ptr::addr_of_mut!((*p).precision).write(work.precision);
        ptr::addr_of_mut!((*p).integrator).write(work.gpu_integrator);
        ptr::addr_of_mut!((*p).stats_mode)
            .write(ffi::fullmag_fdm_stats_mode::FULLMAG_FDM_STATS_NONE);
        // All remaining enum fields have a zero discriminant.
        raw.assume_init()
    }
}

struct Gpu {
    handle: *mut ffi::fullmag_fdm_backend,
    cells: usize,
}
impl Drop for Gpu {
    fn drop(&mut self) {
        unsafe { ffi::fullmag_fdm_backend_destroy(self.handle) }
    }
}

impl Gpu {
    fn new(initial: &[[f64; 3]], work: Workload, spectra: Option<&DemagKernelSpectra>) -> Self {
        assert_eq!(work.demag, spectra.is_some());
        let flat: Vec<f64> = initial.iter().flat_map(|v| v.iter().copied()).collect();
        let mut base = base_plan(work);
        base.grid = ffi::fullmag_fdm_grid_desc {
            nx: work.side as u32,
            ny: work.side as u32,
            nz: 1,
            dx: WIDTH,
            dy: WIDTH,
            dz: WIDTH,
        };
        base.material = ffi::fullmag_fdm_material_desc {
            saturation_magnetisation: MS,
            exchange_stiffness: 1.3e-11,
            damping: 0.1,
            gyromagnetic_ratio: GAMMA,
        };
        base.enable_exchange = 1;
        base.enable_demag = i32::from(work.demag);
        base.has_external_field = 1;
        base.external_field_am = EXTERNAL;
        if let Some(k) = spectra {
            let expected = 2 * k.px * k.py * k.pz;
            for component in [&k.n_xx, &k.n_yy, &k.n_zz, &k.n_xy, &k.n_xz, &k.n_yz] {
                assert_eq!(component.len(), expected);
                assert!(component.iter().all(|v| v.is_finite()));
            }
            // Native creation synchronously uploads all six spectra. The owner
            // remains alive until both handles have been created.
            base.demag_kernel_xx_spectrum = k.n_xx.as_ptr();
            base.demag_kernel_yy_spectrum = k.n_yy.as_ptr();
            base.demag_kernel_zz_spectrum = k.n_zz.as_ptr();
            base.demag_kernel_xy_spectrum = k.n_xy.as_ptr();
            base.demag_kernel_xz_spectrum = k.n_xz.as_ptr();
            base.demag_kernel_yz_spectrum = k.n_yz.as_ptr();
            base.demag_kernel_spectrum_len = expected as u64;
            base.demag_fft_nx = u32::try_from(k.px).unwrap();
            base.demag_fft_ny = u32::try_from(k.py).unwrap();
            base.demag_fft_nz = u32::try_from(k.pz).unwrap();
        }
        base.initial_magnetization_xyz = flat.as_ptr();
        base.initial_magnetization_len = flat.len() as u64;
        let plan = ffi::fullmag_fdm_plan_desc_v2 {
            abi_version: ffi::FULLMAG_FDM_PLAN_DESC_ABI_V2,
            struct_size: size_of::<ffi::fullmag_fdm_plan_desc_v2>() as u32,
            base,
            time_policy: ffi::fullmag_fdm_time_policy_desc_v2 {
                adaptive_enabled: 1,
                adaptive_tolerance_mode:
                    ffi::fullmag_fdm_adaptive_tolerance_mode::FULLMAG_FDM_ADAPTIVE_MAX_ERROR,
                adaptive_atol: 1e-6,
                adaptive_rtol: 0.0,
                adaptive_dt_min: DT,
                adaptive_dt_max: DT,
                adaptive_safety: 0.9,
                adaptive_growth_limit: 2.0,
                adaptive_shrink_limit: 0.2,
                has_adaptive_max_spin_rotation: 0,
                adaptive_max_spin_rotation: 0.0,
                has_adaptive_norm_tolerance: 0,
                adaptive_norm_tolerance: 0.0,
            },
            has_rotated_interfacial_dmi: 0,
            dmi_D_rotated_interfacial: 0.0,
            exchange_operator_mode: 0,
            reserved_exchange_operator: 0,
            exchange_face_x_plus: ptr::null(),
            exchange_face_y_plus: ptr::null(),
            exchange_face_z_plus: ptr::null(),
            exchange_face_len: 0,
        };
        let handle = unsafe { ffi::fullmag_fdm_backend_create_time_policy_v2(&plan) };
        assert!(!handle.is_null(), "create FDM CUDA backend");
        let gpu = Self {
            handle,
            cells: initial.len(),
        };
        gpu.check(ffi::FULLMAG_FDM_OK);
        let error = unsafe { ffi::fullmag_fdm_backend_last_error(handle) };
        assert!(
            error.is_null(),
            "create: {}",
            unsafe { CStr::from_ptr(error) }.to_string_lossy()
        );
        gpu
    }

    fn check(&self, status: i32) {
        if status != ffi::FULLMAG_FDM_OK {
            let error = unsafe { ffi::fullmag_fdm_backend_last_error(self.handle) };
            let message = if error.is_null() {
                "<none>".into()
            } else {
                unsafe { CStr::from_ptr(error) }
                    .to_string_lossy()
                    .into_owned()
            };
            panic!("FDM CUDA status {status}: {message}");
        }
    }

    fn single(&self, expected_step: u64) {
        let mut out: ffi::fullmag_fdm_step_stats = unsafe { std::mem::zeroed() };
        self.check(unsafe { ffi::fullmag_fdm_backend_step(self.handle, DT, &mut out) });
        assert_eq!(out.step, expected_step);
        assert_eq!(out.time_seconds, expected_step as f64 * DT);
        assert_eq!(out.dt_seconds, DT);
    }

    fn batch(&self, final_step: u64, count_expected: usize) {
        let mut out: [ffi::fullmag_fdm_adaptive_batch_step_v1; MAX_BATCH] =
            unsafe { std::mem::zeroed() };
        let mut count = 0;
        self.check(unsafe {
            ffi::fullmag_fdm_backend_step_adaptive_batch_v1(
                self.handle,
                DT,
                final_step as f64 * DT,
                count_expected as u32,
                out.as_mut_ptr(),
                MAX_BATCH as u32,
                &mut count,
            )
        });
        assert_eq!(count as usize, count_expected);
        for (i, record) in out[..count_expected].iter().enumerate() {
            let step = final_step - (count_expected - 1 - i) as u64;
            assert_eq!(record.step, step);
            assert_eq!(record.time_seconds, step as f64 * DT);
            assert_eq!(record.dt_seconds, DT);
            assert_eq!(record.rejected_attempts, 0);
        }
    }

    fn telemetry(&self) -> ffi::fullmag_fdm_adaptive_execution_telemetry_v1 {
        let mut out: ffi::fullmag_fdm_adaptive_execution_telemetry_v1 =
            unsafe { std::mem::zeroed() };
        out.abi_version = ffi::FULLMAG_FDM_ADAPTIVE_EXECUTION_TELEMETRY_ABI_V1;
        out.struct_size = size_of::<ffi::fullmag_fdm_adaptive_execution_telemetry_v1>() as u32;
        self.check(unsafe {
            ffi::fullmag_fdm_backend_get_adaptive_execution_telemetry_v1(self.handle, &mut out)
        });
        assert_eq!(out.accounting_valid, 1);
        out
    }

    fn peak_bytes(&self) -> u64 {
        let mut raw = MaybeUninit::<ffi::fullmag_fdm_gpu_workspace_telemetry_v1>::zeroed();
        let p = raw.as_mut_ptr();
        unsafe {
            ptr::addr_of_mut!((*p).abi_version)
                .write(ffi::FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1);
            ptr::addr_of_mut!((*p).struct_size)
                .write(size_of::<ffi::fullmag_fdm_gpu_workspace_telemetry_v1>() as u32);
        }
        self.check(unsafe {
            ffi::fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(self.handle, p)
        });
        let out = unsafe { raw.assume_init() };
        assert_eq!(out.accounting_valid, 1);
        assert_ne!(
            out.metric_valid_mask & ffi::FULLMAG_FDM_GPU_WORKSPACE_METRIC_FOOTPRINT,
            0
        );
        out.peak_vram_bytes
    }

    fn field(&self) -> Vec<f64> {
        let mut m = vec![0.0; 3 * self.cells];
        self.check(unsafe {
            ffi::fullmag_fdm_backend_copy_field_f64(
                self.handle,
                ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_M,
                m.as_mut_ptr(),
                m.len() as u64,
            )
        });
        m
    }
}

fn max_error(a: impl Iterator<Item = f64>, b: impl Iterator<Item = f64>) -> f64 {
    a.zip(b)
        .map(|(x, y)| {
            assert!(x.is_finite() && y.is_finite());
            (x - y).abs()
        })
        .fold(0.0, f64::max)
}

fn median(mut values: Vec<u128>) -> u128 {
    values.sort_unstable();
    values[values.len() / 2]
}

#[derive(Clone, Copy)]
struct Workload {
    label: &'static str,
    side: usize,
    demag: bool,
    batch: usize,
    precision: ffi::fullmag_fdm_precision,
    cpu_integrator: TimeIntegrator,
    gpu_integrator: ffi::fullmag_fdm_integrator,
}

#[test]
fn fdm_cpu_cuda_batch_performance() {
    use ffi::fullmag_fdm_integrator::{FULLMAG_FDM_INTEGRATOR_DP45, FULLMAG_FDM_INTEGRATOR_RK23};
    use ffi::fullmag_fdm_precision::{FULLMAG_FDM_PRECISION_DOUBLE, FULLMAG_FDM_PRECISION_SINGLE};
    assert!(
        fullmag_runner::is_native_fdm_cuda_available(),
        "CUDA FDM is required"
    );
    let workloads = [
        Workload {
            label: "rk23-fp64-no-demag",
            side: 128,
            demag: false,
            batch: 16,
            precision: FULLMAG_FDM_PRECISION_DOUBLE,
            cpu_integrator: TimeIntegrator::RK23,
            gpu_integrator: FULLMAG_FDM_INTEGRATOR_RK23,
        },
        Workload {
            label: "rk23-fp64-demag",
            side: 128,
            demag: true,
            batch: 4,
            precision: FULLMAG_FDM_PRECISION_DOUBLE,
            cpu_integrator: TimeIntegrator::RK23,
            gpu_integrator: FULLMAG_FDM_INTEGRATOR_RK23,
        },
        Workload {
            label: "rk45-fp64-no-demag",
            side: 128,
            demag: false,
            batch: 16,
            precision: FULLMAG_FDM_PRECISION_DOUBLE,
            cpu_integrator: TimeIntegrator::RK45,
            gpu_integrator: FULLMAG_FDM_INTEGRATOR_DP45,
        },
        Workload {
            label: "rk45-fp64-demag",
            side: 128,
            demag: true,
            batch: 4,
            precision: FULLMAG_FDM_PRECISION_DOUBLE,
            cpu_integrator: TimeIntegrator::RK45,
            gpu_integrator: FULLMAG_FDM_INTEGRATOR_DP45,
        },
        Workload {
            label: "rk23-fp32-small",
            side: 64,
            demag: false,
            batch: 4,
            precision: FULLMAG_FDM_PRECISION_SINGLE,
            cpu_integrator: TimeIntegrator::RK23,
            gpu_integrator: FULLMAG_FDM_INTEGRATOR_RK23,
        },
    ];
    for work in workloads {
        assert!(work.batch > 0 && work.batch <= MAX_BATCH);
        let initial = initial_state(work.side);
        let mut cpu = cpu_session(&initial, work);
        // Match the native runner's open, single-layer Newell realization.
        let spectra = work.demag.then(|| {
            fullmag_engine::compute_newell_kernel_spectra_thin_film_2d(
                work.side, work.side, WIDTH, WIDTH, WIDTH,
            )
        });
        let single = Gpu::new(&initial, work, spectra.as_ref());
        let batch = Gpu::new(&initial, work, spectra.as_ref());
        // Both create calls have completed the host-to-device uploads.
        drop(spectra);
        cpu.step();
        single.single(1);
        batch.batch(1, 1);
        let mut cpu_times = Vec::new();
        let mut single_times = Vec::new();
        let mut batch_times = Vec::new();
        for pair in 0..PAIRS {
            let first_step = 1 + pair * work.batch;
            let end_step = first_step + work.batch;
            let start = Instant::now();
            for _ in 0..work.batch {
                cpu.step();
            }
            cpu_times.push(start.elapsed().as_nanos());
            assert_eq!(cpu.steps, end_step as u64);
            assert_eq!(cpu.state.time_seconds, end_step as f64 * DT);
            let s0 = single.telemetry();
            let b0 = batch.telemetry();
            assert_eq!(
                s0.realization,
                ffi::FULLMAG_FDM_ADAPTIVE_CONTROL_CUDA_CONDITIONAL_GRAPH
            );
            assert_eq!(
                b0.realization,
                ffi::FULLMAG_FDM_ADAPTIVE_CONTROL_CUDA_CONDITIONAL_GRAPH_BATCHED
            );
            let run_single = || {
                let start = Instant::now();
                for step in first_step + 1..=end_step {
                    single.single(step as u64);
                }
                start.elapsed().as_nanos()
            };
            let run_batch = || {
                let start = Instant::now();
                batch.batch(end_step as u64, work.batch);
                start.elapsed().as_nanos()
            };
            let (s_ns, b_ns) = if pair % 2 == 0 {
                (run_single(), run_batch())
            } else {
                let b = run_batch();
                (run_single(), b)
            };
            single_times.push(s_ns);
            batch_times.push(b_ns);
            let s1 = single.telemetry();
            let b1 = batch.telemetry();
            let single_sync =
                s1.terminal_control_host_sync_count - s0.terminal_control_host_sync_count;
            let batch_sync =
                b1.terminal_control_host_sync_count - b0.terminal_control_host_sync_count;
            assert_eq!(single_sync, work.batch as u64);
            assert_eq!(batch_sync, 1);
            if work.batch >= 16 {
                assert!(single_sync >= 10 * batch_sync);
            }
            assert_eq!(
                s1.graph_launch_count - s0.graph_launch_count,
                work.batch as u64
            );
            assert_eq!(
                b1.graph_launch_count - b0.graph_launch_count,
                work.batch as u64
            );
            let s_m = single.field();
            let b_m = batch.field();
            let cpu_m = cpu.state.magnetization().gather_to_aos();
            let cpu_error = max_error(cpu_m.iter().flatten().copied(), b_m.iter().copied());
            let batch_error = max_error(s_m.iter().copied(), b_m.iter().copied());
            let peak = single.peak_bytes().checked_add(batch.peak_bytes()).unwrap();
            assert!(
                peak > 0 && peak <= GPU_BUDGET,
                "GPU workspace budget: {peak}"
            );
            println!("FDM workload={} pair={pair} cpu_ns={} cuda_single_ns={s_ns} cuda_batch_ns={b_ns} time_s={:.17e} steps={end_step} single_sync={single_sync} batch_sync={batch_sync} cpu_batch_max_error={cpu_error:.3e} single_batch_max_error={batch_error:.3e} peak_workspace_bytes={peak}", work.label, cpu_times[pair], cpu.state.time_seconds);
            let (cpu_budget, batch_budget) = if work.precision == FULLMAG_FDM_PRECISION_SINGLE {
                (1e-4, 1e-4)
            } else {
                (1e-8, 1e-11)
            };
            assert!(cpu_error <= cpu_budget, "CPU/CUDA field error {cpu_error}");
            assert!(
                batch_error <= batch_budget,
                "CUDA single/batch field error {batch_error}"
            );
        }
        let cpu_ns = median(cpu_times);
        let single_ns = median(single_times);
        let batch_ns = median(batch_times);
        println!("FDM workload={} median_cpu_ns={cpu_ns} median_cuda_single_ns={single_ns} median_cuda_batch_ns={batch_ns} single_over_batch={:.3} cpu_over_batch={:.3}", work.label, single_ns as f64 / batch_ns as f64, cpu_ns as f64 / batch_ns as f64);
    }
}
