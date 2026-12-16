// Exercise the real slot bookkeeping on CI runners without a CUDA driver.
#include "gpu/cuda/transfer/snapshot_pool.hpp"

#include <array>
#include <cstdio>
#include <thread>

using namespace fullmag::fem;

int main()
{
    FemGpuSnapshotPoolState pool;
    pool.initialized = true;
    std::array<FemGpuSnapshotPoolLease, kFemGpuSnapshotPoolCapacity> leases{};
    std::array<std::thread, kFemGpuSnapshotPoolCapacity> workers;
    for (std::size_t i = 0; i < workers.size(); ++i) {
        workers[i] = std::thread([&, i] {
            std::string error;
            if (!gpu_snapshot_pool_acquire(pool, leases[i], error)) {
                std::fprintf(stderr, "%s\n", error.c_str());
            }
        });
    }
    for (auto &worker : workers) worker.join();
    std::array<bool, kFemGpuSnapshotPoolCapacity> seen{};
    for (const auto &lease : leases) {
        if (lease.slot_index >= seen.size() || seen[lease.slot_index]) return 1;
        seen[lease.slot_index] = true;
    }
    std::string error;
    FemGpuSnapshotPoolLease next;
    if (gpu_snapshot_pool_acquire(pool, next, error)) return 2;
    gpu_snapshot_pool_release(pool, 3, true);
    if (!gpu_snapshot_pool_acquire(pool, next, error) || next.slot_index != 3) return 3;
    gpu_snapshot_pool_release(pool, 3, false);
    if (gpu_snapshot_pool_acquire(pool, next, error)) return 4;
    if (pool.retired_slots.load() != (1u << 3)) return 5;
    for (std::size_t i = 0; i < workers.size(); ++i) {
        workers[i] = std::thread([&, i] { gpu_snapshot_pool_release(pool, i, true); });
    }
    for (auto &worker : workers) worker.join();
    return pool.leased_slots.load() == 0 && pool.retired_slots.load() == 0 ? 0 : 6;
}
