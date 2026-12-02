#pragma once

#include <cuda_runtime.h>
#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace fullmag::fem {
struct HostUnionCsrData;
struct TransferAudit;

struct RigidBodyBlock {
    int first_dof, dof_count, first_mode, mode_count, component_id;
    size_t basis_offset;
};
// Disjoint fine-space row sets. Both coefficient arrays use block-local column-major storage.
struct HostRigidBodyBasis {
    std::vector<RigidBodyBlock> blocks;
    std::vector<int> dofs;
    std::vector<double> r, mr;
    int num_modes = 0;

    // Adapter for existing diagnostic callers that provide global columns.
    bool from_dense(int n, const int *offsets, const int *columns,
        const std::vector<double> &dense_r, const std::vector<double> &dense_mr,
        int modes, std::string &error);
    // fine_to_coarse is empty for the identity or -1 on fine DOFs absent from P1.
    bool coarse_columns(int nc, const std::vector<int> &fine_to_coarse,
        std::vector<double> &packed, std::string &error) const;
};
struct RigidBodyTile { int block, first_local_dof; };

struct RigidBodyMetric;
struct RigidBodySpectrum;

class RigidBodyProjector {
public:
    RigidBodyProjector() = default;
    ~RigidBodyProjector() { release(); }
    RigidBodyProjector(const RigidBodyProjector &) = delete;
    RigidBodyProjector &operator=(const RigidBodyProjector &) = delete;
    bool refresh_rotational_kernel(const int *offsets, const int *columns, const double *krot,
        const uint8_t *essential, uint8_t *direct_pins, cudaStream_t stream, TransferAudit *audit, std::string &error);
    bool initialize(const HostUnionCsrData &csr, const std::vector<double> &r,
                    const std::vector<double> &mr, int modes, std::string &error);
    bool initialize(const HostUnionCsrData &csr, const HostRigidBodyBasis &basis, std::string &error);
    bool project(double *vector, bool transpose, cudaStream_t stream, std::string &error) const;
    bool check_load(const double *load, cudaStream_t stream, TransferAudit *audit, std::string &error) const;
    void release() noexcept;

private:
    bool reduce(const double *basis, const double *vector, bool load_norm,
                cudaStream_t stream, std::string &error) const;
    int block_count_ = 0, tile_count_ = 0, mode_count_ = 0;
    RigidBodyBlock *blocks_ = nullptr;
    RigidBodyTile *tiles_ = nullptr;
    int *dofs_ = nullptr;
    double *r_ = nullptr, *mr_ = nullptr, *euclidean_ = nullptr, *dots_ = nullptr;
    int *failed_ = nullptr;
    int n_dofs_ = 0;
    int *local_dof_ = nullptr;
    RigidBodyMetric *metric_ = nullptr;
    RigidBodySpectrum *spectrum_ = nullptr;
    double *geometric_r_ = nullptr, *geometric_mr_ = nullptr;
    double *action_ = nullptr, *action_bound_ = nullptr;
};
} // namespace fullmag::fem
