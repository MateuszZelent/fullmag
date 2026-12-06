#ifndef FULLMAG_POSTPROCESS_H
#define FULLMAG_POSTPROCESS_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#if defined(_WIN32) && defined(FULLMAG_POSTPROCESS_BUILD_SHARED)
#define FULLMAG_PP_API __declspec(dllexport)
#elif defined(_WIN32) && defined(FULLMAG_POSTPROCESS_USE_SHARED)
#define FULLMAG_PP_API __declspec(dllimport)
#elif defined(__GNUC__) || defined(__clang__)
#define FULLMAG_PP_API __attribute__((visibility("default")))
#else
#define FULLMAG_PP_API
#endif

typedef enum fullmag_pp_status_t {
    FULLMAG_PP_OK = 0,
    FULLMAG_PP_ERR_INVALID_ARG = 1,
    FULLMAG_PP_ERR_OUT_OF_MEMORY = 2,
    FULLMAG_PP_ERR_VRAM_EXCEEDED = 3,
    FULLMAG_PP_ERR_CUDA_UNAVAILABLE = 4,
    FULLMAG_PP_ERR_CUDA_RUNTIME = 5,
    FULLMAG_PP_ERR_INTERNAL = 6
} fullmag_pp_status_t;

typedef enum fullmag_pp_device_policy_t {
    FULLMAG_PP_DEVICE_AUTO = 0,
    FULLMAG_PP_DEVICE_GPU = 1,
    FULLMAG_PP_DEVICE_CPU = 2
} fullmag_pp_device_policy_t;

typedef enum fullmag_pp_exec_mode_t {
    FULLMAG_PP_EXEC_CPU = 0,
    FULLMAG_PP_EXEC_GPU_FULL = 1,
    FULLMAG_PP_EXEC_GPU_TILED = 2
} fullmag_pp_exec_mode_t;

typedef enum fullmag_pp_baseline_t {
    FULLMAG_PP_BASELINE_RAW = 0,
    FULLMAG_PP_BASELINE_INITIAL = 1,
    FULLMAG_PP_BASELINE_MEAN = 2,
    FULLMAG_PP_BASELINE_INITIAL_AND_MEAN = 3,
    FULLMAG_PP_BASELINE_REFERENCE_M0 = 4
} fullmag_pp_baseline_t;

typedef enum fullmag_pp_detrend_t {
    FULLMAG_PP_DETREND_NONE = 0,
    FULLMAG_PP_DETREND_MEAN = 1,
    FULLMAG_PP_DETREND_LINEAR = 2
} fullmag_pp_detrend_t;

typedef enum fullmag_pp_window_t {
    FULLMAG_PP_WINDOW_RECT = 0,
    FULLMAG_PP_WINDOW_HANN = 1,
    FULLMAG_PP_WINDOW_HAMMING = 2,
    FULLMAG_PP_WINDOW_BLACKMAN_HARRIS = 3,
    FULLMAG_PP_WINDOW_KAISER = 4,
    FULLMAG_PP_WINDOW_TUKEY = 5,
    FULLMAG_PP_WINDOW_FLATTOP = 6
} fullmag_pp_window_t;

typedef enum fullmag_pp_fft_method_t {
    FULLMAG_PP_FFT_COHERENT_MEAN = 1,     /* Method 1: |FFT(<m(r, t)>_r)|^2 */
    FULLMAG_PP_FFT_INCOHERENT_POWER = 2   /* Method 2: <|FFT(m(r, t))|^2>_r */
} fullmag_pp_fft_method_t;

typedef enum fullmag_pp_orth_avg_mode_t {
    FULLMAG_PP_ORTH_COHERENT_MAGNETIZATION = 0,
    FULLMAG_PP_ORTH_INCOHERENT_POWER = 1
} fullmag_pp_orth_avg_mode_t;

typedef enum fullmag_pp_fold_agg_t {
    FULLMAG_PP_FOLD_SUM = 0,
    FULLMAG_PP_FOLD_MAX = 1
} fullmag_pp_fold_agg_t;

/* Component selection bitmask */
enum {
    FULLMAG_PP_COMP_MX = 1u << 0,
    FULLMAG_PP_COMP_MY = 1u << 1,
    FULLMAG_PP_COMP_MZ = 1u << 2,
    FULLMAG_PP_COMP_TRANSVERSE = 1u << 3
};

typedef struct fullmag_pp_device_info_v1 {
    uint32_t has_cuda;
    uint32_t has_cufft;
    uint32_t has_cublas;
    uint32_t has_cudss;
    uint32_t has_mkl_dfti;
    uint32_t has_openmp;
    uint32_t cpu_threads;
    uint32_t cuda_device_count;
    uint64_t total_vram_bytes;
    uint64_t free_vram_bytes;
    char device_name[128];
} fullmag_pp_device_info_v1;

typedef struct fullmag_pp_telemetry_v1 {
    uint32_t requested_policy;      /* fullmag_pp_device_policy_t */
    uint32_t executed_mode;         /* fullmag_pp_exec_mode_t */
    uint32_t used_mkl_dfti;
    uint32_t tile_count;
    uint64_t estimated_vram_bytes;
    uint64_t free_vram_bytes;
    uint64_t usable_vram_bytes;
    double elapsed_ms;
    char fallback_reason[128];
    char backend_label[64];
} fullmag_pp_telemetry_v1;

typedef struct fullmag_pp_slice_grid_v1 {
    /* Input logical dimensions of `data` (row-major [t, z, y, x, c]) */
    uint64_t nt;
    uint64_t nz;
    uint64_t ny;
    uint64_t nx;
    uint64_t nc;
    double dt_s;
    double dx_m;
    double dy_m;
    double dz_m;
    /* Strides (>= 1): [t, z, y, x] */
    uint64_t stride_t;
    uint64_t stride_z;
    uint64_t stride_y;
    uint64_t stride_x;
    /* Optional block-mean downsample target sizes (0 = disabled): [z, y, x] */
    uint64_t downsample_z;
    uint64_t downsample_y;
    uint64_t downsample_x;
} fullmag_pp_slice_grid_v1;

typedef struct fullmag_pp_preprocess_v1 {
    uint32_t component_mask;        /* FULLMAG_PP_COMP_* bitmask */
    uint32_t baseline_mode;         /* fullmag_pp_baseline_t */
    uint32_t detrend_mode;          /* fullmag_pp_detrend_t */
    uint32_t window_kind;           /* fullmag_pp_window_t */
    double window_param;            /* Kaiser beta (default 6.0) or Tukey alpha (default 0.5) */
    uint32_t remove_dc_bin;         /* 1 = explicitly zero f=0 bin after FFT */
    uint32_t zero_pad_factor;       /* >= 1 (ignored if explicit_n_fft > 0) */
    uint64_t explicit_n_fft;        /* 0 = derive from nt_eff * zero_pad_factor */
    double f_min_hz;                /* 0 = no lower cutoff */
    double f_max_hz;                /* 0 = Nyquist */
    /* Transverse tangent basis (used when FULLMAG_PP_COMP_TRANSVERSE is selected; if all 0, auto-computed) */
    double e1[3];
    double e2[3];
} fullmag_pp_preprocess_v1;

typedef struct fullmag_pp_temporal_fft_req_v1 {
    fullmag_pp_slice_grid_v1 grid;
    fullmag_pp_preprocess_v1 pre;
    uint32_t fft_method;            /* fullmag_pp_fft_method_t */
    uint32_t device_policy;         /* fullmag_pp_device_policy_t */
    /* Optional VRAM budget override in bytes (0 = query cudaMemGetInfo with safety reserve) */
    uint64_t vram_budget_override_bytes;
    /* Input f64 array [nt * nz * ny * nx * nc] */
    const double *data;
    /* Optional external reference m0 [nz * ny * nx * nc] for BASELINE_REFERENCE_M0 */
    const double *reference_m0;
    /* Optional active magnetic cell mask [nz * ny * nx] (non-zero = active; NULL = all active) */
    const uint8_t *active_mask;
    /* Optional focus frequencies [n_focus] for simultaneous 3D complex mode volume extraction */
    const double *focus_freqs_hz;
    uint64_t n_focus;
} fullmag_pp_temporal_fft_req_v1;

typedef struct fullmag_pp_temporal_fft_out_v1 {
    /* Resolved effective dimensions after striding / downsampling */
    uint64_t nt_eff;
    uint64_t nz_eff;
    uint64_t ny_eff;
    uint64_t nx_eff;
    uint64_t n_fft;
    uint64_t n_freq;
    uint64_t n_out_components;      /* Number of scalar/complex channels extracted */
    double dt_eff_s;
    double dx_eff_m;
    double dy_eff_m;
    double dz_eff_m;
    /* Caller-allocated arrays of length >= n_freq (NULL allowed for unneeded outputs) */
    double *frequencies_hz;
    double *psd;
    double *power_spectrum;
    double *amplitude_spectrum;
    double *chi_real;
    double *chi_imag;
    /* Optional caller-allocated 3D complex mode volumes:
       length >= n_focus * nz_eff * ny_eff * nx_eff * n_mode_channels
       where n_mode_channels = number of extracted components (1..3). */
    double *modes_re;
    double *modes_im;
    fullmag_pp_telemetry_v1 telemetry;
} fullmag_pp_temporal_fft_out_v1;

typedef struct fullmag_pp_dispersion_req_v1 {
    fullmag_pp_slice_grid_v1 grid;
    fullmag_pp_preprocess_v1 pre;
    /* 1 = 1D S(k, f) along axis_angle_deg; 2 = 2D k-space S(kx, ky, f) */
    uint32_t dim_mode;
    /* Propagation angle in degrees in XY plane (0 = +X, 90 = +Y) for dim_mode == 1 */
    double axis_angle_deg;
    uint32_t space_window_kind;     /* fullmag_pp_window_t */
    double space_window_param;
    uint32_t k_zero_pad_factor;     /* >= 1 */
    uint32_t orth_avg_mode;         /* fullmag_pp_orth_avg_mode_t */
    /* Optional Brillouin zone folding (fold_period_m <= 0 disables folding) */
    double fold_period_m;
    uint32_t fold_agg;              /* fullmag_pp_fold_agg_t */
    double focus_freq_hz;           /* For 2D IFC slice extraction when dim_mode == 2 */
    uint32_t device_policy;         /* fullmag_pp_device_policy_t */
    uint64_t vram_budget_override_bytes;
    const double *data;
    const double *reference_m0;
    const uint8_t *active_mask;
} fullmag_pp_dispersion_req_v1;

typedef struct fullmag_pp_dispersion_out_v1 {
    uint64_t nt_eff;
    uint64_t nz_eff;
    uint64_t ny_eff;
    uint64_t nx_eff;
    uint64_t n_fft;
    uint64_t n_freq;
    uint64_t nk1;
    uint64_t nk2;                   /* 1 for dim_mode == 1 */
    double dt_eff_s;
    double dx_eff_m;
    double dy_eff_m;
    double dz_eff_m;
    /* Caller-allocated buffers:
       frequencies_hz: [n_freq]
       psd: [n_freq]
       k1_axis_rad_per_m: [nk1]
       k2_axis_rad_per_m: [nk2] (dim_mode == 2)
       heatmap_2d:
         - dim_mode == 1: [n_freq * nk1] row-major S(f, k)
         - dim_mode == 2: [nk1 * nk2] row-major IFC slice S(kx, ky, focus_freq_hz)
       ridge_freq_hz: [nk1 * nk2] (dim_mode == 2; NULL allowed for dim_mode == 1)
       cube_s_kf: optional [nk1 * nk2 * n_freq] full 3D spectral cube (NULL if not requested)
       folded_k_axis: optional [nk1_folded]
       folded_heatmap: optional [n_freq * nk1_folded]
    */
    double *frequencies_hz;
    double *psd;
    double *k1_axis_rad_per_m;
    double *k2_axis_rad_per_m;
    double *heatmap_2d;
    double *ridge_freq_hz;
    double *cube_s_kf;
    uint64_t folded_nk;
    double *folded_k_axis;
    double *folded_heatmap;
    fullmag_pp_telemetry_v1 telemetry;
} fullmag_pp_dispersion_out_v1;

/* FEM unstructured-mesh dispersion via cuBLAS ZGEMM / OpenMP GEMM:
   S(k_j, f) = sum_c | sum_i w_i * exp(-i k_j . r_i) * M_c(r_i, f) |^2 */
typedef struct fullmag_pp_fem_dispersion_req_v1 {
    uint64_t n_nodes;
    uint64_t n_freq;
    uint64_t n_k;
    uint64_t n_components;          /* 1..3 */
    uint32_t device_policy;         /* fullmag_pp_device_policy_t */
    uint64_t vram_budget_override_bytes;
    /* positions_m: [n_nodes * 3] (x, y, z) */
    const double *positions_m;
    /* weights: [n_nodes] nodal volume/Ms weights (NULL = uniform 1/n_nodes) */
    const double *weights;
    /* k_vectors_rad_per_m: [n_k * 3] (kx, ky, kz) */
    const double *k_vectors_rad_per_m;
    /* Complex nodal temporal spectra: [n_components * n_nodes * n_freq] */
    const double *spectra_re;
    const double *spectra_im;
} fullmag_pp_fem_dispersion_req_v1;

typedef struct fullmag_pp_fem_dispersion_out_v1 {
    /* Caller-allocated [n_freq * n_k] row-major S(f, k) */
    double *power_fk;
    fullmag_pp_telemetry_v1 telemetry;
} fullmag_pp_fem_dispersion_out_v1;

/* Asymmetric Least Squares (ALS / Tikhonov) baseline estimation:
   1D: (W + lambda * D2^T D2) z = W y
   2D: (W + lambda * (Dx^T Dx + Dy^T Dy)) z = W y (cuDSS SPD Cholesky on GPU when available) */
typedef struct fullmag_pp_als_baseline_req_v1 {
    uint64_t rows;                  /* 1 for 1D spectrum, >1 for 2D heatmap */
    uint64_t cols;
    double lambda;                  /* Smoothness penalty (e.g. 1e4..1e6) */
    double p_asymmetry;             /* Peak asymmetry weight in (0, 1), e.g. 0.01 */
    uint32_t n_iterations;          /* e.g. 8..12 */
    uint32_t device_policy;         /* fullmag_pp_device_policy_t */
    uint64_t vram_budget_override_bytes;
    const double *input;            /* [rows * cols] */
} fullmag_pp_als_baseline_req_v1;

typedef struct fullmag_pp_als_baseline_out_v1 {
    double *baseline;               /* [rows * cols], optional (NULL allowed) */
    double *corrected;              /* [rows * cols] = input - baseline, optional */
    fullmag_pp_telemetry_v1 telemetry;
} fullmag_pp_als_baseline_out_v1;

/* Query hardware capabilities & current CUDA free/total VRAM. */
FULLMAG_PP_API fullmag_pp_status_t fullmag_pp_device_info(
    fullmag_pp_device_info_v1 *out_info,
    char *err_buf,
    size_t err_buf_len);

/* Resolve effective output dimensions after striding / downsampling / zero-padding
   so callers can pre-allocate exact output buffers before running FFT/dispersion. */
FULLMAG_PP_API fullmag_pp_status_t fullmag_pp_resolve_effective_dims(
    const fullmag_pp_slice_grid_v1 *grid,
    const fullmag_pp_preprocess_v1 *pre,
    uint32_t dim_mode,              /* 0 = temporal_fft, 1 = dispersion_1d, 2 = dispersion_2d */
    double axis_angle_deg,
    uint32_t k_zero_pad_factor,
    uint64_t *out_nt_eff,
    uint64_t *out_nz_eff,
    uint64_t *out_ny_eff,
    uint64_t *out_nx_eff,
    uint64_t *out_n_fft,
    uint64_t *out_n_freq,
    uint64_t *out_nk1,
    uint64_t *out_nk2,
    double *out_dt_eff,
    double *out_dx_eff,
    double *out_dy_eff,
    double *out_dz_eff,
    char *err_buf,
    size_t err_buf_len);

/* Plan VRAM vs CPU execution mode ahead of compute (no heavy allocation). */
FULLMAG_PP_API fullmag_pp_status_t fullmag_pp_plan_memory(
    uint64_t required_full_bytes,
    uint64_t required_tile_bytes,
    uint32_t device_policy,
    uint64_t vram_budget_override_bytes,
    fullmag_pp_telemetry_v1 *out_plan,
    char *err_buf,
    size_t err_buf_len);

/* Batched Temporal FFT (Method 1 & Method 2) + simultaneous multi-peak 3D mode extraction. */
FULLMAG_PP_API fullmag_pp_status_t fullmag_pp_temporal_fft(
    const fullmag_pp_temporal_fft_req_v1 *req,
    fullmag_pp_temporal_fft_out_v1 *out,
    char *err_buf,
    size_t err_buf_len);

/* 1D S(k, f) and 2D k-space S(kx, ky, f) Space-Time Dispersion + optional BZ folding. */
FULLMAG_PP_API fullmag_pp_status_t fullmag_pp_dispersion(
    const fullmag_pp_dispersion_req_v1 *req,
    fullmag_pp_dispersion_out_v1 *out,
    char *err_buf,
    size_t err_buf_len);

/* FEM unstructured-mesh dispersion via cuBLAS ZGEMM / OpenMP tiled GEMM. */
FULLMAG_PP_API fullmag_pp_status_t fullmag_pp_fem_dispersion(
    const fullmag_pp_fem_dispersion_req_v1 *req,
    fullmag_pp_fem_dispersion_out_v1 *out,
    char *err_buf,
    size_t err_buf_len);

/* 1D/2D Asymmetric Least Squares (ALS / Tikhonov) background removal (cuDSS SPD when available). */
FULLMAG_PP_API fullmag_pp_status_t fullmag_pp_als_baseline(
    const fullmag_pp_als_baseline_req_v1 *req,
    fullmag_pp_als_baseline_out_v1 *out,
    char *err_buf,
    size_t err_buf_len);

#ifdef __cplusplus
}
#endif

#endif /* FULLMAG_POSTPROCESS_H */
