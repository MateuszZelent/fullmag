#pragma once

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME

#include "gpu/cuda/state/gpu_state.hpp"

#include <string>
#include <vector>

namespace fullmag::fem {

// Internal operator qualification only. No stage, solver, or ABI owns this
// object. Prepare takes a snapshot of a mapped MFEM assembly on the host.
// All calls, including destruction, use the same CUDA device/default stream.
class MappedGpuExchange {
public:
    MappedGpuExchange() = default;
    ~MappedGpuExchange();
    MappedGpuExchange(const MappedGpuExchange &) = delete;
    MappedGpuExchange &operator=(const MappedGpuExchange &) = delete;

    bool prepare(const Context &ctx, std::string &error);
    bool upload_input(const std::vector<double> &xyz, std::string &error);
    // Launch exchange and both energy reductions without a transfer or sync.
    bool apply(std::string &error);

    // Borrowed device buffers. Synchronize before host consumption. No partial
    // result survives a failed setup, input replacement, or failed launch.
    const double *volumes() const { return ready_ ? gpu_.mesh_metrics.lumped_mass : nullptr; }
    const double *moments() const { return ready_ ? gpu_.mesh_metrics.ms_weighted_node_volumes : nullptr; }
    const FemGpuComponentField *field() const { return applied_ ? &gpu_.fields.h_ex : nullptr; }
    // Entries 0 and 1 are exchange and external energy, in joules.
    const double *energies() const { return applied_ ? gpu_.reductions.scalar_result : nullptr; }
    const TransferAudit &audit() const { return audit_; }

private:
    // The operator owns only the buffers it uses. No RK or demag workspace.
    FemGpuState gpu_{};
    TransferAudit audit_{};
    bool ready_ = false;
    bool input_ready_ = false;
    bool applied_ = false;
};

} // namespace fullmag::fem

#endif
