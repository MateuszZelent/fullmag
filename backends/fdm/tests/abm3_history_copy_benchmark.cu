// Synthetic single-layer ABM3 transaction-copy cost model. This does not time
// the solver or qualify its end-to-end speed. The old model copies m, three
// history fields and a predictor copy. The current model copies m once,
// reuses it for the predictor and retains the three history handles.
#include <cuda_runtime.h>

#include <algorithm>
#include <array>
#include <cstdio>
#include <exception>
#include <stdexcept>
#include <string>
#include <vector>

namespace {

constexpr size_t cells = 1024 * 1024;
constexpr size_t components = 3;
constexpr size_t field_elements = components * cells;
constexpr int repetitions = 32;
constexpr int pairs = 5;

void check(cudaError_t status, const char *operation) {
    if (status != cudaSuccess) {
        throw std::runtime_error(std::string(operation) + ": " +
                                 cudaGetErrorString(status));
    }
}

struct DeviceBuffer {
    void *data = nullptr;
    explicit DeviceBuffer(size_t bytes) { check(cudaMalloc(&data, bytes), "cudaMalloc"); }
    ~DeviceBuffer() { if (data) cudaFree(data); }
    DeviceBuffer(const DeviceBuffer &) = delete;
    DeviceBuffer &operator=(const DeviceBuffer &) = delete;
};

struct Stream {
    cudaStream_t value = nullptr;
    Stream() { check(cudaStreamCreateWithFlags(&value, cudaStreamNonBlocking), "create stream"); }
    ~Stream() { if (value) cudaStreamDestroy(value); }
};

struct Event {
    cudaEvent_t value = nullptr;
    Event() { check(cudaEventCreate(&value), "create event"); }
    ~Event() { if (value) cudaEventDestroy(value); }
};

template <typename Scalar>
void copy_field(Scalar *dst, const Scalar *src, cudaStream_t stream) {
    // Match the solver's structure-of-arrays field copies.
    for (size_t component = 0; component < components; ++component) {
        check(cudaMemcpyAsync(dst + component * cells, src + component * cells,
                              cells * sizeof(Scalar), cudaMemcpyDeviceToDevice, stream),
              "copy component");
    }
}

template <typename Scalar>
void run_copies(bool legacy, Scalar *out, const Scalar *in, cudaStream_t stream) {
    if (legacy) {
        // m backup, three history backups, separate predictor copy.
        copy_field(out, in, stream);
        for (size_t history = 0; history < 3; ++history) {
            copy_field(out + (history + 1) * field_elements,
                       in + (history + 1) * field_elements, stream);
        }
        copy_field(out + 4 * field_elements, in, stream);
    } else {
        // The three history fields remain accessible through their handles.
        copy_field(out + 5 * field_elements, in, stream);
    }
}

template <typename Scalar>
void verify(bool legacy, const Scalar *out, const std::vector<Scalar> &input,
            cudaStream_t stream) {
    std::vector<Scalar> result(field_elements);
    const size_t count = legacy ? 5 : 1;
    for (size_t field = 0; field < count; ++field) {
        const size_t out_field = legacy ? field : 5;
        const size_t in_field = legacy && field > 0 && field < 4 ? field : 0;
        check(cudaMemcpyAsync(result.data(), out + out_field * field_elements,
                              field_elements * sizeof(Scalar), cudaMemcpyDeviceToHost, stream),
              "read result");
        check(cudaStreamSynchronize(stream), "synchronize result");
        if (!std::equal(result.begin(), result.end(),
                        input.begin() + in_field * field_elements)) {
            throw std::runtime_error("copied field differs from input");
        }
    }
}

template <typename Scalar>
float measure(bool legacy, Scalar *out, const Scalar *in,
              const std::vector<Scalar> &input, cudaStream_t stream,
              cudaEvent_t start, cudaEvent_t stop) {
    check(cudaMemsetAsync(out, 0, 6 * field_elements * sizeof(Scalar), stream),
          "clear output");
    check(cudaEventRecord(start, stream), "record start");
    for (int repeat = 0; repeat < repetitions; ++repeat) {
        run_copies(legacy, out, in, stream);
    }
    check(cudaEventRecord(stop, stream), "record stop");
    check(cudaEventSynchronize(stop), "synchronize stop");
    float ms = 0.0f;
    check(cudaEventElapsedTime(&ms, start, stop), "elapsed time");
    if (!(ms > 0.0f)) throw std::runtime_error("invalid elapsed time");
    verify(legacy, out, input, stream);
    return ms / repetitions;
}

template <typename Scalar>
void benchmark(const char *precision) {
    std::vector<Scalar> input(4 * field_elements);
    for (size_t field = 0; field < 4; ++field) {
        for (size_t i = 0; i < field_elements; ++i) {
            input[field * field_elements + i] = static_cast<Scalar>(
                1 + (i * 17 + i / 97 + field * 31) % 1021) / static_cast<Scalar>(1024);
        }
    }
    DeviceBuffer device_input(input.size() * sizeof(Scalar));
    DeviceBuffer device_output(6 * field_elements * sizeof(Scalar));
    auto *in = static_cast<Scalar *>(device_input.data);
    auto *out = static_cast<Scalar *>(device_output.data);
    Stream stream;
    Event start;
    Event stop;
    check(cudaMemcpyAsync(in, input.data(), input.size() * sizeof(Scalar),
                          cudaMemcpyHostToDevice, stream.value), "upload input");
    check(cudaStreamSynchronize(stream.value), "synchronize upload");

    // Warm up both paths and verify the outputs outside the measured pairs.
    (void)measure(true, out, in, input, stream.value, start.value, stop.value);
    (void)measure(false, out, in, input, stream.value, start.value, stop.value);
    std::array<float, pairs> legacy_ms{};
    std::array<float, pairs> current_ms{};
    for (int pair = 0; pair < pairs; ++pair) {
        const bool legacy_first = (pair % 2 == 0);
        const float first = measure(legacy_first, out, in, input, stream.value,
                                    start.value, stop.value);
        const float second = measure(!legacy_first, out, in, input, stream.value,
                                     start.value, stop.value);
        legacy_ms[pair] = legacy_first ? first : second;
        current_ms[pair] = legacy_first ? second : first;
        std::printf("ABM3 synthetic %s pair=%d legacy_ms=%.6f current_ms=%.6f\n",
                    precision, pair + 1, legacy_ms[pair], current_ms[pair]);
    }
    std::sort(legacy_ms.begin(), legacy_ms.end());
    std::sort(current_ms.begin(), current_ms.end());
    std::printf("ABM3 synthetic %s cells=%zu legacy_payload_bytes=%zu "
                "current_payload_bytes=%zu median_legacy_ms=%.6f "
                "median_current_ms=%.6f ratio=%.3f verified=1\n",
                precision, cells, 15 * cells * sizeof(Scalar),
                3 * cells * sizeof(Scalar), legacy_ms[pairs / 2],
                current_ms[pairs / 2], legacy_ms[pairs / 2] / current_ms[pairs / 2]);
}

} // namespace

int main() {
    try {
        benchmark<float>("fp32");
        benchmark<double>("fp64");
        return 0;
    } catch (const std::exception &error) {
        std::fprintf(stderr, "ABM3 copy benchmark failed: %s\n", error.what());
        return 1;
    }
}
