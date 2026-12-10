#include "gpu/frequency_domain/modal_cudss_shift.hpp"

#include "fullmag_fem_mtj_eigen.h"
#include "gpu/frequency_domain/modal_augmented_pencil.hpp"
#include "gpu/frequency_domain/modal_cudss_device_graph.hpp"

#include <cudss.h>

#include <algorithm>
#include <array>
#include <complex>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <limits>
#include <vector>

namespace fullmag::fem::frequency_domain::gpu {

namespace {

bool is_pencil_hermitian(const OpenAirboxAugmentedPencil &pencil) noexcept
{
    const auto &csr = pencil.complex_csr;
    const auto n = csr.row_count;
    if (csr.row_offsets.size() != n + 1 || csr.column_indices.size() != csr.values.size()) {
        return false;
    }
    double max_abs = 0.0;
    for (const auto &v : csr.values) {
        max_abs = std::max(max_abs, std::abs(v));
    }
    const double tolerance =
        128.0 * std::numeric_limits<double>::epsilon() * std::max(1.0, max_abs);
    for (std::uint64_t row = 0; row < n; ++row) {
        const auto begin = csr.row_offsets[row];
        const auto end = csr.row_offsets[row + 1];
        for (auto idx = begin; idx < end; ++idx) {
            const auto col = csr.column_indices[idx];
            if (col >= n) {
                return false;
            }
            const auto c_begin = csr.column_indices.begin() + csr.row_offsets[col];
            const auto c_end = csr.column_indices.begin() + csr.row_offsets[col + 1];
            const auto found =
                std::lower_bound(c_begin, c_end, static_cast<std::uint32_t>(row));
            const std::complex<double> opposite =
                (found != c_end && *found == static_cast<std::uint32_t>(row))
                    ? csr.values[static_cast<std::size_t>(found - csr.column_indices.begin())]
                    : std::complex<double>{};
            const double diff = std::abs(csr.values[idx] - std::conj(opposite));
            if (!std::isfinite(diff) || diff > tolerance) {
                return false;
            }
        }
    }
    return true;
}

} // namespace

struct CudssModalShift::Impl {
    enum class WorkspacePhase { factorization, warm_solve, reused_solve };

    struct Workspace {
        void *pointer = nullptr;
        std::size_t bytes = 0;
        bool available = false;
    };

    cudaStream_t stream = nullptr;
    cudssHandle_t handle = nullptr;
    cudssConfig_t config = nullptr;
    cudssData_t data = nullptr;
    cudssMatrix_t matrix = nullptr;
    cudssMatrix_t rhs_descriptor = nullptr;
    cudssMatrix_t solution_descriptor = nullptr;
    std::uint32_t *row_offsets = nullptr;
    std::uint32_t *columns = nullptr;
    double2 *entries = nullptr;
    double2 *rhs = nullptr;
    double2 *solution = nullptr;
    WorkspacePhase phase = WorkspacePhase::factorization;
    std::vector<Workspace> solve_workspace;
    std::optional<int> negative_inertia;
    std::int32_t last_perturbed_pivots = 0;
    std::size_t block_elements = 0;
    std::uint64_t dimension = 0;
    std::size_t nnz = 0;
    int current_block_columns = 0;
    int rhs_capacity_columns = 0;
    std::vector<std::uint32_t> pattern_row_offsets;
    std::vector<std::uint32_t> pattern_columns;
    std::size_t analysis_count = 0;
    std::size_t factorization_count = 0;
    std::size_t warm_solve_count = 0;
    std::size_t last_csr_upload_count = 0;
    std::size_t last_csr_upload_bytes = 0;
    CudssSymbolicMemoryObservation symbolic_memory_observation{};
    bool use_hermitian = true;
    bool solve_prepared = false;
    std::unique_ptr<CudssDeviceGraph> device_replay;

    ~Impl() { (void)close(); }

    bool release_solve_workspace() noexcept
    {
        bool ok = true;
        for (const auto &slot : solve_workspace) {
            if (slot.pointer != nullptr) {
                ok = (cudaFreeAsync(slot.pointer, stream) == cudaSuccess) && ok;
            }
        }
        solve_workspace.clear();
        solve_prepared = false;
        return ok;
    }

    bool release_matrix_and_data() noexcept
    {
        bool released = true;
        if (device_replay) {
            released = device_replay->close() && released;
            device_replay.reset();
        }
        phase = WorkspacePhase::factorization;
        if (data != nullptr) {
            released = (cudssDataDestroy(handle, data) == CUDSS_STATUS_SUCCESS) && released;
            data = nullptr;
        }
        for (auto descriptor : {solution_descriptor, rhs_descriptor, matrix}) {
            if (descriptor != nullptr) {
                released = (cudssMatrixDestroy(descriptor) == CUDSS_STATUS_SUCCESS) && released;
            }
        }
        solution_descriptor = rhs_descriptor = matrix = nullptr;
        released = release_solve_workspace() && released;
        for (auto *buffer : {static_cast<void *>(solution), static_cast<void *>(rhs),
                             static_cast<void *>(entries), static_cast<void *>(columns),
                             static_cast<void *>(row_offsets)}) {
            if (buffer != nullptr) {
                released = (cudaFreeAsync(buffer, stream) == cudaSuccess) && released;
            }
        }
        solution = rhs = entries = nullptr;
        columns = row_offsets = nullptr;
        dimension = 0;
        nnz = 0;
        block_elements = 0;
        current_block_columns = 0;
        rhs_capacity_columns = 0;
        pattern_row_offsets.clear();
        pattern_columns.clear();
        negative_inertia = std::nullopt;
        use_hermitian = true;
        return released;
    }

    bool close() noexcept
    {
        if (stream == nullptr) {
            return true;
        }
        bool released = cudaStreamSynchronize(stream) == cudaSuccess;
        released = release_matrix_and_data() && released;
        if (config != nullptr) {
            released = (cudssConfigDestroy(config) == CUDSS_STATUS_SUCCESS) && released;
            config = nullptr;
        }
        if (handle != nullptr) {
            released = (cudssDestroy(handle) == CUDSS_STATUS_SUCCESS) && released;
            handle = nullptr;
        }
        released = (cudaStreamSynchronize(stream) == cudaSuccess) && released;
        stream = nullptr;
        return released;
    }

    // During warm solve remember cuDSS's actual workspace requests. Subsequent
    // enqueues can only claim these existing allocations, including under
    // CUDA graph capture. Factorization storage follows cuDSS's own lifetime.
    static int allocate(void *context, void **output, std::size_t bytes, cudaStream_t on_stream) noexcept
    {
        auto &state = *static_cast<Impl *>(context);
        if (on_stream != state.stream) {
            return cudaErrorInvalidValue;
        }
        // cuDSS may request a zero-size temporary even when warm-up
        // leaves no reusable slots (e.g. one- and two-column tiny systems).
        if (bytes == 0) {
            *output = nullptr;
            return cudaSuccess;
        }
        if (state.phase == WorkspacePhase::reused_solve) {
            const auto slot = std::find_if(state.solve_workspace.begin(), state.solve_workspace.end(),
                [bytes](const Workspace &candidate) { return candidate.available && candidate.bytes >= bytes; });
            if (slot == state.solve_workspace.end()) {
                return cudaErrorMemoryAllocation;
            }
            slot->available = false;
            *output = slot->pointer;
            return cudaSuccess;
        }
        const auto status = cudaMallocAsync(output, bytes, on_stream);
        if (status == cudaSuccess && state.phase == WorkspacePhase::warm_solve && *output != nullptr) {
            try {
                state.solve_workspace.push_back({*output, bytes, false});
            } catch (...) {
                cudaFreeAsync(*output, on_stream);
                *output = nullptr;
                return cudaErrorMemoryAllocation;
            }
        }
        return status;
    }

    static int release(void *context, void *pointer, std::size_t bytes, cudaStream_t on_stream) noexcept
    {
        auto &state = *static_cast<Impl *>(context);
        if (on_stream != state.stream) {
            return cudaErrorInvalidValue;
        }
        if (pointer == nullptr && bytes == 0) {
            return cudaSuccess;
        }
        const auto slot = std::find_if(state.solve_workspace.begin(), state.solve_workspace.end(),
            [pointer](const Workspace &candidate) { return candidate.pointer == pointer; });
        if (slot == state.solve_workspace.end()) {
            // A hot solve may recycle its own warmed workspace only.
            return state.phase == WorkspacePhase::reused_solve
                ? cudaErrorInvalidValue : cudaFreeAsync(pointer, on_stream);
        }
        if (slot->available) {
            return cudaErrorInvalidValue;
        }
        slot->available = true;
        return cudaSuccess;
    }

    bool solve() noexcept
    {
        return cudssExecute(handle, CUDSS_PHASE_SOLVE, config, data, matrix, solution_descriptor, rhs_descriptor)
            == CUDSS_STATUS_SUCCESS;
    }

    template <class T>
    bool upload(T *&target, const void *input, std::size_t count)
    {
        const auto bytes = sizeof(T) * count;
        return cudaMallocAsync(reinterpret_cast<void **>(&target), bytes, stream) == cudaSuccess &&
            cudaMemcpyAsync(target, input, bytes, cudaMemcpyHostToDevice, stream) == cudaSuccess;
    }

    const char *check_device_memory_budget(
        std::optional<std::size_t> device_budget_cap_bytes,
        bool include_live_free_memory = true) noexcept
    {
        // cuDSS 0.8 reports stable and peak device bytes in slots 0 and 1.
        std::array<std::int64_t, 16> estimates{};
        std::size_t written = 0;
        if (cudssDataGet(handle, data, CUDSS_DATA_MEMORY_ESTIMATES, estimates.data(),
                         sizeof(estimates), &written) != CUDSS_STATUS_SUCCESS ||
            written < 2u * sizeof(estimates[0]) || estimates[1] <= 0) {
            return "cudss_peak_memory_estimate_unavailable";
        }

        const auto stable = estimates[0] > 0 ? static_cast<std::uint64_t>(estimates[0]) : 0u;
        const auto peak = static_cast<std::uint64_t>(estimates[1]);
        if (!include_live_free_memory) {
            if (device_budget_cap_bytes.has_value() && peak > *device_budget_cap_bytes) {
                std::fprintf(stderr,
                             "fullmag: modal cuDSS refactorization rejected before launch: "
                             "estimated_peak_device_bytes=%llu device_budget_bytes=%zu\n",
                             static_cast<unsigned long long>(peak), *device_budget_cap_bytes);
                return "cudss_peak_memory_budget_exceeded";
            }
            // Audit M6: Verify live free VRAM covers incremental peak scratch above
            // the already-allocated steady-state factor during refactorization.
            std::size_t free_bytes = 0;
            std::size_t total_bytes = 0;
            if (cudaMemGetInfo(&free_bytes, &total_bytes) != cudaSuccess ||
                total_bytes == 0 || free_bytes > total_bytes) {
                return "cudss_device_memory_budget_unavailable";
            }
            constexpr std::size_t minimum_reserve_bytes = 512u * 1024u * 1024u;
            const std::size_t reserve = std::max(minimum_reserve_bytes, total_bytes / 20u);
            const std::size_t available = free_bytes > reserve ? free_bytes - reserve : 0;
            const std::uint64_t incremental_peak = peak > stable ? (peak - stable) : 0u;
            if (incremental_peak > available) {
                std::fprintf(stderr,
                             "fullmag: modal cuDSS refactorization rejected before launch: "
                             "estimated_incremental_peak_bytes=%llu device_available_bytes=%zu "
                             "device_free_bytes=%zu device_reserve_bytes=%zu\n",
                             static_cast<unsigned long long>(incremental_peak), available,
                             free_bytes, reserve);
                return "cudss_peak_memory_budget_exceeded";
            }
            return nullptr;
        }

        symbolic_memory_observation = {};
        std::size_t free_bytes = 0;
        std::size_t total_bytes = 0;
        if (cudaMemGetInfo(&free_bytes, &total_bytes) != cudaSuccess ||
            total_bytes == 0 || free_bytes > total_bytes) {
            return "cudss_device_memory_budget_unavailable";
        }

        constexpr std::size_t minimum_reserve_bytes = 512u * 1024u * 1024u;
        const std::size_t reserve = std::max(minimum_reserve_bytes, total_bytes / 20u);
        const std::size_t available = free_bytes > reserve ? free_bytes - reserve : 0;
        const std::size_t budget = std::min(available, device_budget_cap_bytes.value_or(available));
        symbolic_memory_observation.available = true;
        symbolic_memory_observation.estimated_peak_device_bytes = peak;
        symbolic_memory_observation.effective_hard_capacity_bytes = static_cast<std::uint64_t>(budget);
        symbolic_memory_observation.device_free_bytes_at_analysis = static_cast<std::uint64_t>(free_bytes);
        symbolic_memory_observation.device_hard_reserve_bytes = static_cast<std::uint64_t>(reserve);
        symbolic_memory_observation.device_total_bytes_at_analysis = static_cast<std::uint64_t>(total_bytes);
        if (peak > budget) {
            std::fprintf(stderr,
                         "fullmag: modal cuDSS factorization rejected before launch: "
                         "estimated_peak_device_bytes=%llu device_budget_bytes=%zu "
                         "device_free_bytes=%zu device_reserve_bytes=%zu\n",
                         static_cast<unsigned long long>(peak), budget, free_bytes, reserve);
            return "cudss_peak_memory_budget_exceeded";
        }
        return nullptr;
    }

    const char *setup_matrix_and_analyze(
        const OpenAirboxAugmentedPencil &pencil, int block_columns,
        std::optional<std::size_t> device_budget_cap_bytes,
        bool force_general)
    {
        const auto &csr = pencil.complex_csr;
        const auto dim = static_cast<std::int64_t>(csr.row_count);
        dimension = csr.row_count;
        nnz = csr.values.size();
        current_block_columns = block_columns;
        rhs_capacity_columns = block_columns;
        block_elements = static_cast<std::size_t>(dim) * static_cast<std::size_t>(block_columns);
        const auto block_bytes = block_elements * sizeof(double2);
        if (cudssDataCreate(handle, &data) != CUDSS_STATUS_SUCCESS) {
            return "cudss_workspace_initialization_failed";
        }
        if (!upload(row_offsets, csr.row_offsets.data(), csr.row_offsets.size()) ||
            !upload(columns, csr.column_indices.data(), csr.column_indices.size()) ||
            !upload(entries, csr.values.data(), csr.values.size()) ||
            cudaMallocAsync(reinterpret_cast<void **>(&rhs), block_bytes, stream) != cudaSuccess ||
            cudaMallocAsync(reinterpret_cast<void **>(&solution), block_bytes, stream) != cudaSuccess ||
            cudaMemsetAsync(rhs, 0, block_bytes, stream) != cudaSuccess) {
            return "cudss_device_buffers_failed";
        }
        last_csr_upload_count = 3;
        last_csr_upload_bytes =
            csr.row_offsets.size() * sizeof(std::uint32_t) +
            csr.column_indices.size() * sizeof(std::uint32_t) +
            csr.values.size() * sizeof(double2);
        use_hermitian = !force_general && is_pencil_hermitian(pencil);
        const cudssMatrixType_t matrix_type =
            use_hermitian ? CUDSS_MTYPE_HERMITIAN : CUDSS_MTYPE_GENERAL;
        const cudssMatrixViewType_t matrix_view =
            use_hermitian ? CUDSS_MVIEW_LOWER : CUDSS_MVIEW_FULL;
        if (cudssMatrixCreateCsr(&matrix, dim, dim, static_cast<std::int64_t>(csr.values.size()),
                row_offsets, nullptr, columns, entries, CUDSS_R_32I, CUDSS_R_32I, CUDSS_C_64F,
                matrix_type, matrix_view, CUDSS_BASE_ZERO) != CUDSS_STATUS_SUCCESS ||
            cudssMatrixCreateDn(&rhs_descriptor, dim, block_columns, dim, rhs,
                CUDSS_C_64F, CUDSS_LAYOUT_COL_MAJOR) != CUDSS_STATUS_SUCCESS ||
            cudssMatrixCreateDn(&solution_descriptor, dim, block_columns, dim, solution,
                CUDSS_C_64F, CUDSS_LAYOUT_COL_MAJOR) != CUDSS_STATUS_SUCCESS) {
            return "cudss_matrix_descriptors_failed";
        }

        phase = WorkspacePhase::factorization;
        if (cudssExecute(handle, CUDSS_PHASE_ANALYSIS, config, data, matrix,
                         solution_descriptor, rhs_descriptor) != CUDSS_STATUS_SUCCESS ||
            cudaStreamSynchronize(stream) != cudaSuccess) {
            return "cudss_symbolic_analysis_failed";
        }
        ++analysis_count;
        pattern_row_offsets = csr.row_offsets;
        pattern_columns = csr.column_indices;
        if (const char *failure = check_device_memory_budget(device_budget_cap_bytes, true)) {
            return failure;
        }
        return nullptr;
    }

    const char *factorize_and_maybe_warm_solve(bool prepare_for_solve)
    {
        phase = WorkspacePhase::factorization;
        negative_inertia = std::nullopt;
        last_perturbed_pivots = 0;
        solve_prepared = false;
        if (cudssExecute(handle, CUDSS_PHASE_FACTORIZATION, config, data, matrix,
                         solution_descriptor, rhs_descriptor) != CUDSS_STATUS_SUCCESS ||
            cudaStreamSynchronize(stream) != cudaSuccess) {
            return "cudss_cuda_factorization_failed";
        }
        ++factorization_count;
        int info = 0;
        std::size_t written = 0;
        if (cudssDataGet(handle, data, CUDSS_DATA_INFO, &info, sizeof(info), &written) != CUDSS_STATUS_SUCCESS ||
            written != sizeof(info) || info != 0) {
            return "cudss_factorization_info_failed";
        }
        if (use_hermitian) {
            std::int32_t perturbed_pivots = 0;
            std::array<std::int32_t, 2> inertia{};
            if (cudssDataGet(handle, data, CUDSS_DATA_NPIVOTS, &perturbed_pivots, sizeof(perturbed_pivots), &written)
                    == CUDSS_STATUS_SUCCESS && written == sizeof(perturbed_pivots)) {
                last_perturbed_pivots = perturbed_pivots;
                if (perturbed_pivots == 0 &&
                    cudssDataGet(handle, data, CUDSS_DATA_INERTIA, inertia.data(), sizeof(inertia), &written)
                        == CUDSS_STATUS_SUCCESS && written == sizeof(inertia) && inertia[0] >= 0 && inertia[1] >= 0 &&
                    static_cast<std::int64_t>(inertia[0]) + inertia[1] == static_cast<std::int64_t>(dimension)) {
                    negative_inertia = inertia[1];
                }
            }
        }
        if (!prepare_for_solve) {
            return nullptr;
        }
        const auto block_bytes = block_elements * sizeof(double2);
        if (cudaMemsetAsync(rhs, 0, block_bytes, stream) != cudaSuccess) {
            return "cudss_workspace_warm_solve_failed";
        }
        phase = WorkspacePhase::warm_solve;
        if (!solve() || cudaStreamSynchronize(stream) != cudaSuccess) {
            return "cudss_workspace_warm_solve_failed";
        }
        ++warm_solve_count;
        solve_prepared = true;
        phase = WorkspacePhase::reused_solve;
        return nullptr;
    }

    const char *initialize(const OpenAirboxAugmentedPencil &pencil, int block_columns,
                           std::optional<std::size_t> device_budget_cap_bytes,
                           bool prepare_for_solve,
                           bool force_general)
    {
        static_assert(sizeof(std::complex<double>) == sizeof(double2));
        static_assert(sizeof(std::uint32_t) == sizeof(std::int32_t));
        if (cudssCreate(&handle) != CUDSS_STATUS_SUCCESS ||
            cudssSetStream(handle, stream) != CUDSS_STATUS_SUCCESS ||
            cudssConfigCreate(&config) != CUDSS_STATUS_SUCCESS) {
            return "cudss_context_initialization_failed";
        }
        cudssDeviceMemHandler_t handler{};
        handler.ctx = this;
        handler.device_alloc = allocate;
        handler.device_free = release;
        std::strcpy(handler.name, "fullmag-modal-workspace");
        if (cudssSetDeviceMemHandler(handle, &handler) != CUDSS_STATUS_SUCCESS) {
            return "cudss_workspace_initialization_failed";
        }
        const int disabled = 0;
        for (const auto property : {CUDSS_CONFIG_HYBRID_MEMORY_MODE, CUDSS_CONFIG_HYBRID_EXECUTE_MODE}) {
            if (cudssConfigSet(config, property, &disabled, sizeof(disabled)) != CUDSS_STATUS_SUCCESS) {
                return "cudss_device_policy_failed";
            }
        }
        // R-4: Enable 1 step of cuDSS iterative refinement to tighten backward error
        // on ill-conditioned stretched thin-film + airbox meshes while remaining
        // fully device-resident and CUDA-Graph capturable.
        const int ir_steps = 1;
        if (cudssConfigSet(config, CUDSS_CONFIG_IR_N_STEPS, &ir_steps, sizeof(ir_steps)) != CUDSS_STATUS_SUCCESS) {
            return "cudss_device_policy_failed";
        }
        if (const char *failure = setup_matrix_and_analyze(
                pencil, block_columns, device_budget_cap_bytes, force_general)) {
            return failure;
        }
        return factorize_and_maybe_warm_solve(prepare_for_solve);
    }

    const char *refactor(const OpenAirboxAugmentedPencil &pencil, int block_columns,
                         std::optional<std::size_t> device_budget_cap_bytes,
                         bool prepare_for_solve,
                         bool force_general)
    {
        if (stream == nullptr || handle == nullptr || config == nullptr) {
            return "cudss_context_initialization_failed";
        }
        if (cudaStreamSynchronize(stream) != cudaSuccess) {
            return "cudss_refactor_stream_sync_failed";
        }
        if (device_replay) {
            if (!device_replay->close()) {
                return "cudss_refactor_replay_close_failed";
            }
            device_replay.reset();
        }
        if (!release_solve_workspace()) {
            return "cudss_refactor_workspace_release_failed";
        }
        phase = WorkspacePhase::factorization;
        negative_inertia = std::nullopt;

        const auto &csr = pencil.complex_csr;
        const bool next_hermitian = !force_general && is_pencil_hermitian(pencil);
        const bool same_pattern = data != nullptr && matrix != nullptr &&
            rhs_descriptor != nullptr && solution_descriptor != nullptr &&
            rhs != nullptr && solution != nullptr &&
            next_hermitian == use_hermitian &&
            csr.row_count == dimension && csr.values.size() == nnz &&
            csr.row_offsets == pattern_row_offsets &&
            csr.column_indices == pattern_columns;
        if (!same_pattern) {
            if (!release_matrix_and_data() || cudaStreamSynchronize(stream) != cudaSuccess) {
                return "cudss_refactor_pattern_reset_failed";
            }
            if (const char *failure = setup_matrix_and_analyze(
                    pencil, block_columns, device_budget_cap_bytes, force_general)) {
                return failure;
            }
            return factorize_and_maybe_warm_solve(prepare_for_solve);
        }

        const auto values_bytes = csr.values.size() * sizeof(double2);
        if (cudaMemcpyAsync(entries, csr.values.data(), values_bytes, cudaMemcpyHostToDevice, stream) != cudaSuccess ||
            cudssMatrixSetValues(matrix, entries) != CUDSS_STATUS_SUCCESS) {
            return "cudss_device_buffers_failed";
        }
        last_csr_upload_count = 1;
        last_csr_upload_bytes = values_bytes;

        const auto dim = static_cast<std::int64_t>(dimension);
        if (block_columns != current_block_columns) {
            current_block_columns = 0;
            block_elements = 0;
            if (rhs_descriptor != nullptr) {
                if (cudssMatrixDestroy(rhs_descriptor) != CUDSS_STATUS_SUCCESS) {
                    return "cudss_matrix_descriptors_failed";
                }
                rhs_descriptor = nullptr;
            }
            if (solution_descriptor != nullptr) {
                if (cudssMatrixDestroy(solution_descriptor) != CUDSS_STATUS_SUCCESS) {
                    return "cudss_matrix_descriptors_failed";
                }
                solution_descriptor = nullptr;
            }
            if (block_columns > rhs_capacity_columns) {
                rhs_capacity_columns = 0;
                if (rhs != nullptr) {
                    if (cudaFreeAsync(rhs, stream) != cudaSuccess) {
                        return "cudss_device_buffers_failed";
                    }
                    rhs = nullptr;
                }
                if (solution != nullptr) {
                    if (cudaFreeAsync(solution, stream) != cudaSuccess) {
                        return "cudss_device_buffers_failed";
                    }
                    solution = nullptr;
                }
                const auto new_bytes = static_cast<std::size_t>(dim) *
                    static_cast<std::size_t>(block_columns) * sizeof(double2);
                if (cudaMallocAsync(reinterpret_cast<void **>(&rhs), new_bytes, stream) != cudaSuccess ||
                    cudaMallocAsync(reinterpret_cast<void **>(&solution), new_bytes, stream) != cudaSuccess) {
                    return "cudss_device_buffers_failed";
                }
                rhs_capacity_columns = block_columns;
            }
            if (cudssMatrixCreateDn(&rhs_descriptor, dim, block_columns, dim, rhs,
                    CUDSS_C_64F, CUDSS_LAYOUT_COL_MAJOR) != CUDSS_STATUS_SUCCESS ||
                cudssMatrixCreateDn(&solution_descriptor, dim, block_columns, dim, solution,
                    CUDSS_C_64F, CUDSS_LAYOUT_COL_MAJOR) != CUDSS_STATUS_SUCCESS) {
                return "cudss_matrix_descriptors_failed";
            }
            current_block_columns = block_columns;
            block_elements = static_cast<std::size_t>(dim) * static_cast<std::size_t>(block_columns);
        }

        // Audit M6: Always verify memory budget (cap + live incremental free VRAM) before refactorization
        if (const char *failure = check_device_memory_budget(device_budget_cap_bytes, false)) {
            return failure;
        }
        return factorize_and_maybe_warm_solve(prepare_for_solve);
    }
};

namespace {

bool valid_pencil_input(const OpenAirboxAugmentedPencil &pencil, int block_columns) noexcept
{
    const auto count = pencil.complex_csr.row_count;
    return block_columns >= 1 && count != 0 &&
        count <= std::numeric_limits<std::size_t>::max() / sizeof(double2) / static_cast<std::size_t>(block_columns) &&
        count == pencil.complex_csr.column_count && !pencil.complex_csr.values.empty() &&
        pencil.complex_csr.row_offsets.size() == count + 1 &&
        pencil.complex_csr.values.size() == pencil.complex_csr.column_indices.size();
}

} // namespace

CudssModalShift::CudssModalShift() : state_(std::make_unique<Impl>()) {}
CudssModalShift::~CudssModalShift() = default;

std::unique_ptr<CudssModalShift> CudssModalShift::create(
    const OpenAirboxAugmentedPencil &pencil, int block_columns, cudaStream_t stream, const char **failure,
    std::optional<std::size_t> device_budget_cap_bytes, bool prepare_for_solve, bool force_general)
{
    if (failure == nullptr) {
        return nullptr;
    }
    if (stream == nullptr || !valid_pencil_input(pencil, block_columns)) {
        *failure = "cudss_invalid_device_factor_input";
        return nullptr;
    }
    auto factor = std::unique_ptr<CudssModalShift>(new CudssModalShift);
    factor->state_->stream = stream;
    *failure = factor->state_->initialize(
        pencil, block_columns, device_budget_cap_bytes, prepare_for_solve, force_general);
    if (*failure != nullptr) {
        return nullptr;
    }
    return factor;
}

bool CudssModalShift::refactor_for_shift(
    const OpenAirboxAugmentedPencil &pencil, int block_columns, const char **failure,
    std::optional<std::size_t> device_budget_cap_bytes, bool prepare_for_solve, bool force_general)
{
    if (failure == nullptr) {
        return false;
    }
    *failure = nullptr;
    if (!valid_pencil_input(pencil, block_columns)) {
        *failure = "cudss_invalid_device_factor_input";
        return false;
    }
    *failure = state_->refactor(
        pencil, block_columns, device_budget_cap_bytes, prepare_for_solve, force_general);
    return *failure == nullptr;
}

std::uint32_t CudssModalShift::cudss_matrix_type_code() const noexcept
{
    if (state_->matrix == nullptr) {
        return FULLMAG_FEM_CUDSS_MTYPE_NONE;
    }
    return state_->use_hermitian
        ? FULLMAG_FEM_CUDSS_MTYPE_HERMITIAN
        : FULLMAG_FEM_CUDSS_MTYPE_GENERAL;
}

std::uint32_t CudssModalShift::cudss_matrix_view_code() const noexcept
{
    if (state_->matrix == nullptr) {
        return FULLMAG_FEM_CUDSS_MVIEW_NONE;
    }
    return state_->use_hermitian
        ? FULLMAG_FEM_CUDSS_MVIEW_LOWER
        : FULLMAG_FEM_CUDSS_MVIEW_FULL;
}

CudssSymbolicMemoryObservation CudssModalShift::symbolic_memory_observation() const noexcept
{
    return state_->symbolic_memory_observation;
}

double2 *CudssModalShift::rhs() noexcept { return state_->rhs; }
const double2 *CudssModalShift::solution() const noexcept { return state_->solution; }
const std::uint32_t *CudssModalShift::device_row_offsets() const noexcept { return state_->row_offsets; }
const std::uint32_t *CudssModalShift::device_columns() const noexcept { return state_->columns; }
const double2 *CudssModalShift::device_entries() const noexcept { return state_->entries; }
std::uint64_t CudssModalShift::dimension() const noexcept { return state_->dimension; }
std::size_t CudssModalShift::nnz() const noexcept { return state_->nnz; }
int CudssModalShift::block_columns() const noexcept { return state_->current_block_columns; }
std::size_t CudssModalShift::analysis_count() const noexcept { return state_->analysis_count; }
std::size_t CudssModalShift::factorization_count() const noexcept { return state_->factorization_count; }
std::size_t CudssModalShift::warm_solve_count() const noexcept { return state_->warm_solve_count; }
std::size_t CudssModalShift::last_csr_upload_count() const noexcept { return state_->last_csr_upload_count; }
std::size_t CudssModalShift::last_csr_upload_bytes() const noexcept { return state_->last_csr_upload_bytes; }
std::optional<int> CudssModalShift::negative_inertia() const noexcept { return state_->negative_inertia; }
std::int32_t CudssModalShift::last_perturbed_pivots() const noexcept { return state_->last_perturbed_pivots; }
bool CudssModalShift::enqueue() noexcept { return state_->solve_prepared && state_->solve(); }

bool CudssModalShift::prepare_device_replay(const char **failure)
{
    if (!failure) {
        return false;
    }
    *failure = nullptr;
    if (!state_->solve_prepared) {
        *failure = "cudss_replay_requires_warm_solve";
        return false;
    }
    if (state_->device_replay) {
        return true;
    }
    state_->device_replay = CudssDeviceGraph::prepare(
        state_->stream, state_->rhs, state_->solution, state_->block_elements,
        [this] { return state_->solve(); }, failure);
    return static_cast<bool>(state_->device_replay);
}

bool CudssModalShift::enqueue_device_replay() noexcept
{
    return state_->device_replay && state_->device_replay->launch(state_->stream);
}

std::size_t CudssModalShift::device_replay_nodes() const noexcept
{
    return state_->device_replay ? state_->device_replay->node_count() : 0;
}

bool CudssModalShift::close() noexcept { return state_->close(); }

} // namespace fullmag::fem::frequency_domain::gpu
