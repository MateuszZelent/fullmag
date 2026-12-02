#include "cuda_wait_mode_policy.hpp"

#include <cassert>
#include <condition_variable>
#include <iostream>
#include <mutex>
#include <optional>
#include <string>
#include <thread>
#include <vector>

namespace {

constexpr unsigned int kScheduleAuto = 0x00U;
constexpr unsigned int kScheduleSpin = 0x01U;
constexpr unsigned int kScheduleYield = 0x02U;
constexpr unsigned int kScheduleBlocking = 0x04U;
constexpr unsigned int kScheduleMask = 0x07U;
constexpr unsigned int kMapHost = 0x08U;
constexpr unsigned int kLmemResizeToMax = 0x10U;
constexpr unsigned int kSyncMemops = 0x80U;
constexpr unsigned int kWritableNonScheduleFlags =
    kLmemResizeToMax | kSyncMemops;

struct MockCudaRuntime {
    int active_device = 0;
    unsigned int device_flags[2] = {
        kMapHost | kLmemResizeToMax | kScheduleSpin,
        kMapHost | kSyncMemops | kScheduleAuto};
    bool reject_map_host_on_set = true;
    bool ignore_schedule_write = false;
    int force_get_device_error = 0;
    int force_set_device_error = 0;
    int force_get_flags_error = 0;
    int force_set_flags_error = 0;
    std::vector<int> set_device_calls;
    std::vector<unsigned int> set_flags_calls;
    std::vector<std::string> call_order;

    static MockCudaRuntime *from(void *ctx) {
        return static_cast<MockCudaRuntime *>(ctx);
    }

    static int get_device(void *ctx, int *device) {
        auto *self = from(ctx);
        self->call_order.push_back("get_device");
        if (self->force_get_device_error != 0) {
            return self->force_get_device_error;
        }
        *device = self->active_device;
        return 0;
    }

    static int set_device(void *ctx, int device) {
        auto *self = from(ctx);
        self->call_order.push_back("set_device");
        self->set_device_calls.push_back(device);
        if (self->force_set_device_error != 0) {
            return self->force_set_device_error;
        }
        if (device < 0 || device >= 2) {
            return 101;
        }
        self->active_device = device;
        return 0;
    }

    static int get_device_flags(void *ctx, unsigned int *flags) {
        auto *self = from(ctx);
        self->call_order.push_back("get_device_flags");
        if (self->force_get_flags_error != 0) {
            return self->force_get_flags_error;
        }
        *flags = self->device_flags[self->active_device];
        return 0;
    }

    static int set_device_flags(void *ctx, unsigned int flags) {
        auto *self = from(ctx);
        self->call_order.push_back("set_device_flags");
        self->set_flags_calls.push_back(flags);
        if (self->force_set_flags_error != 0) {
            return self->force_set_flags_error;
        }
        if (self->reject_map_host_on_set && (flags & kMapHost) != 0U) {
            return 1;
        }
        if (!self->ignore_schedule_write) {
            self->device_flags[self->active_device] =
                (self->device_flags[self->active_device] & kMapHost) | flags;
        }
        return 0;
    }

    static const char *error_string(void * /*ctx*/, int code) {
        switch (code) {
        case 1:
            return "invalid argument (cudaDeviceMapHost rejected)";
        case 101:
            return "invalid device ordinal";
        case 202:
            return "injected driver failure";
        default:
            return "mock cuda error";
        }
    }
};

fullmag::fdm::CudaWaitModeMaskConfig make_mask_config() {
    return fullmag::fdm::CudaWaitModeMaskConfig{
        kScheduleMask,
        kScheduleAuto,
        kScheduleSpin,
        kScheduleYield,
        kScheduleBlocking,
        kWritableNonScheduleFlags};
}

fullmag::fdm::CudaWaitModePolicyOps make_ops(MockCudaRuntime &rt) {
    return fullmag::fdm::CudaWaitModePolicyOps{
        &rt,
        &MockCudaRuntime::get_device,
        &MockCudaRuntime::set_device,
        &MockCudaRuntime::get_device_flags,
        &MockCudaRuntime::set_device_flags,
        &MockCudaRuntime::error_string};
}

void test_compute_set_device_flags_strips_read_only_bits() {
    const auto cfg = make_mask_config();
    const unsigned int input =
        kMapHost | kLmemResizeToMax | kSyncMemops | kScheduleBlocking | 0x40U;
    assert(fullmag::fdm::compute_cuda_set_device_flags(input, kScheduleYield, cfg) ==
           (kLmemResizeToMax | kSyncMemops | kScheduleYield));
    assert(fullmag::fdm::compute_cuda_set_device_flags(kMapHost | kScheduleSpin, kScheduleAuto, cfg) ==
           kScheduleAuto);
    assert(fullmag::fdm::compute_cuda_set_device_flags(kMapHost, kScheduleSpin, cfg) ==
           kScheduleSpin);
}

void test_binds_active_device_without_env_override_and_strips_map_host() {
    MockCudaRuntime rt;
    const auto cfg = make_mask_config();
    auto ops = make_ops(rt);
    int out_device = -1;
    fullmag_cuda_wait_mode_provenance_v1 prov{};
    std::string error;

    const bool ok = fullmag::fdm::resolve_and_apply_cuda_wait_mode(
        std::nullopt, "yield", cfg, ops, out_device, prov, error);
    assert(ok);
    assert(error.empty());
    assert(out_device == 0);
    assert(rt.set_device_calls.size() == 1 && rt.set_device_calls[0] == 0);
    assert(rt.call_order.size() >= 3);
    assert(rt.call_order[0] == "get_device");
    assert(rt.call_order[1] == "set_device");
    assert(rt.call_order[2] == "get_device_flags");
    assert(rt.set_flags_calls.size() == 1);
    assert((rt.set_flags_calls[0] & kMapHost) == 0U);
    assert(rt.set_flags_calls[0] == (kLmemResizeToMax | kScheduleYield));
    assert((rt.device_flags[0] & kScheduleMask) == kScheduleYield);
    assert((rt.device_flags[1] & kScheduleMask) == kScheduleAuto);
    assert(prov.abi_version == FULLMAG_CUDA_WAIT_MODE_PROVENANCE_ABI_V1);
    assert(prov.struct_size == sizeof(fullmag_cuda_wait_mode_provenance_v1));
    assert(prov.requested_mode == FULLMAG_CUDA_WAIT_MODE_REQUEST_YIELD);
    assert(prov.resolution == FULLMAG_CUDA_WAIT_MODE_RESOLUTION_REQUESTED);
    assert(prov.effective_mode == FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_YIELD);
    assert(prov.effective_schedule_flags == kScheduleYield);
}

void test_explicit_second_device_isolation_and_default_mode() {
    MockCudaRuntime rt;
    const auto cfg = make_mask_config();
    auto ops = make_ops(rt);
    int out_device = -1;
    fullmag_cuda_wait_mode_provenance_v1 prov{};
    std::string error;

    assert(fullmag::fdm::resolve_and_apply_cuda_wait_mode(
        1, "blocking", cfg, ops, out_device, prov, error));
    assert(out_device == 1);
    assert(rt.set_device_calls.back() == 1);
    assert(rt.set_flags_calls.back() == (kSyncMemops | kScheduleBlocking));
    assert((rt.device_flags[0] & kScheduleMask) == kScheduleSpin);
    assert((rt.device_flags[1] & kScheduleMask) == kScheduleBlocking);
    assert(prov.requested_mode == FULLMAG_CUDA_WAIT_MODE_REQUEST_BLOCKING);
    assert(prov.resolution == FULLMAG_CUDA_WAIT_MODE_RESOLUTION_REQUESTED);
    assert(prov.effective_mode == FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_BLOCKING);

    // Default wait mode still binds active device, does not call set_device_flags,
    // and reports CUDA default resolution with current device schedule.
    rt.active_device = 0;
    const size_t before_set_flags = rt.set_flags_calls.size();
    assert(fullmag::fdm::resolve_and_apply_cuda_wait_mode(
        std::nullopt, nullptr, cfg, ops, out_device, prov, error));
    assert(out_device == 0);
    assert(rt.set_device_calls.back() == 0);
    assert(rt.set_flags_calls.size() == before_set_flags);
    assert(prov.requested_mode == FULLMAG_CUDA_WAIT_MODE_REQUEST_DEFAULT);
    assert(prov.resolution == FULLMAG_CUDA_WAIT_MODE_RESOLUTION_CUDA_DEFAULT);
    assert(prov.effective_mode == FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_SPIN);
}

void test_error_paths_propagate_diagnostics() {
    MockCudaRuntime rt;
    const auto cfg = make_mask_config();
    auto ops = make_ops(rt);
    int out_device = -1;
    fullmag_cuda_wait_mode_provenance_v1 prov{};
    std::string error;

    assert(!fullmag::fdm::resolve_and_apply_cuda_wait_mode(
        std::nullopt, "turbo", cfg, ops, out_device, prov, error));
    assert(error.find("turbo") != std::string::npos);

    rt.force_set_device_error = 101;
    assert(!fullmag::fdm::resolve_and_apply_cuda_wait_mode(
        5, "spin", cfg, ops, out_device, prov, error));
    assert(error.find("cudaSetDevice failed: invalid device ordinal") != std::string::npos);
    rt.force_set_device_error = 0;

    rt.force_set_flags_error = 202;
    assert(!fullmag::fdm::resolve_and_apply_cuda_wait_mode(
        0, "spin", cfg, ops, out_device, prov, error));
    assert(error.find("cudaSetDeviceFlags failed: injected driver failure") != std::string::npos);
    rt.force_set_flags_error = 0;

    rt.ignore_schedule_write = true;
    assert(!fullmag::fdm::resolve_and_apply_cuda_wait_mode(
        0, "yield", cfg, ops, out_device, prov, error));
    assert(error.find("was not applied by CUDA") != std::string::npos);
}

thread_local std::string g_mock_thread_last_create_error;

void test_concurrent_thread_local_error_isolation() {
    std::mutex mu;
    std::condition_variable cv;
    int phase = 0;

    std::string observed_a1;
    std::string observed_a2;
    std::string observed_b1;
    std::string observed_b2;

    std::thread t_a([&]() {
        g_mock_thread_last_create_error = "thread A cudaSetDeviceFlags failed";
        {
            std::unique_lock<std::mutex> lock(mu);
            phase += 1;
            cv.notify_all();
            cv.wait(lock, [&]() { return phase >= 2; });
        }
        observed_a1 = g_mock_thread_last_create_error;
        {
            std::unique_lock<std::mutex> lock(mu);
            phase += 1;
            cv.notify_all();
            cv.wait(lock, [&]() { return phase >= 4; });
        }
        observed_a2 = g_mock_thread_last_create_error;
    });

    std::thread t_b([&]() {
        {
            std::unique_lock<std::mutex> lock(mu);
            cv.wait(lock, [&]() { return phase >= 1; });
            g_mock_thread_last_create_error = "thread B invalid ordinal";
            phase += 1;
            cv.notify_all();
            cv.wait(lock, [&]() { return phase >= 3; });
        }
        observed_b1 = g_mock_thread_last_create_error;
        g_mock_thread_last_create_error.clear();
        observed_b2 = g_mock_thread_last_create_error;
        {
            std::unique_lock<std::mutex> lock(mu);
            phase += 1;
            cv.notify_all();
        }
    });

    t_a.join();
    t_b.join();

    assert(observed_a1 == "thread A cudaSetDeviceFlags failed");
    assert(observed_a2 == "thread A cudaSetDeviceFlags failed");
    assert(observed_b1 == "thread B invalid ordinal");
    assert(observed_b2.empty());
}

} // namespace

int main() {
    test_compute_set_device_flags_strips_read_only_bits();
    test_binds_active_device_without_env_override_and_strips_map_host();
    test_explicit_second_device_isolation_and_default_mode();
    test_error_paths_propagate_diagnostics();
    test_concurrent_thread_local_error_isolation();
    std::cout << "cuda_wait_mode_policy_contract: all assertions passed\n";
    return 0;
}
