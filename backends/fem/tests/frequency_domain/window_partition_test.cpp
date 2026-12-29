#include "cpu/frequency_domain/window_partition.hpp"

#include <cmath>
#include <cstdio>
#include <cstdlib>

namespace fd = fullmag::fem::frequency_domain;

namespace {

void check(bool condition, const char *message)
{
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", message);
        std::exit(1);
    }
}

void window_partition_covers_requested_interval()
{
    fd::FrequencyWindowPartitionRequest request{};
    request.frequency_min_hz = 1.0e8;
    request.frequency_max_hz = 5.0e9;
    request.requested_mode_count = 20;

    const fd::FrequencyWindowPartition partition =
        fd::partition_frequency_window(request);

    check(!partition.subwindows.empty(), "partition must create at least one subwindow");
    check(partition.subwindows.front().requested_min_hz <= request.frequency_min_hz,
          "first subwindow starts at requested minimum");
    check(partition.subwindows.back().requested_max_hz >= request.frequency_max_hz,
          "last subwindow ends at requested maximum");
    check(partition.subwindows.size() <= 16,
          "partition must honor the default maximum subwindow count");
    for (std::size_t i = 1; i < partition.subwindows.size(); ++i) {
        const fd::FrequencySubwindow &previous = partition.subwindows[i - 1];
        const fd::FrequencySubwindow &current = partition.subwindows[i];
        check(previous.requested_max_hz == current.requested_min_hz,
              "requested subwindows must be contiguous");
    }
}

void window_partition_adds_guard_bands()
{
    fd::FrequencyWindowPartitionRequest request{};
    request.frequency_min_hz = 1.0e8;
    request.frequency_max_hz = 5.0e9;
    request.requested_mode_count = 20;

    const fd::FrequencyWindowPartition partition =
        fd::partition_frequency_window(request);

    check(partition.subwindows.size() > 1, "wide window must be partitioned");
    const fd::FrequencySubwindow &first = partition.subwindows.front();
    check(first.search_min_hz < first.requested_min_hz,
          "first subwindow should include a lower guard band");
    check(first.search_max_hz > first.requested_max_hz,
          "first subwindow should include an upper guard band");
    check(first.shift_hz == 0.5 * (first.requested_min_hz + first.requested_max_hz),
          "shift must be the subwindow midpoint");
    check(first.guard_modes_per_shift >= 4, "guard mode count must have a floor");
}

void window_partition_never_uses_negative_frequency()
{
    fd::FrequencyWindowPartitionRequest request{};
    request.frequency_min_hz = 1.0e6;
    request.frequency_max_hz = 3.0e6;
    request.requested_mode_count = 3;
    request.guard_fraction = 2.0;

    const fd::FrequencyWindowPartition partition =
        fd::partition_frequency_window(request);

    for (const fd::FrequencySubwindow &subwindow : partition.subwindows) {
        check(subwindow.search_min_hz >= 0.0,
              "guarded lower search frequency must never be negative");
    }
}

void window_partition_is_continuous_at_zero_lower_bound()
{
    fd::FrequencyWindowPartitionRequest zero_min{};
    zero_min.frequency_min_hz = 0.0;
    zero_min.frequency_max_hz = 100.0e9;
    zero_min.requested_mode_count = 32;

    fd::FrequencyWindowPartitionRequest tiny_min = zero_min;
    tiny_min.frequency_min_hz = 1.0;

    const fd::FrequencyWindowPartition p0 = fd::partition_frequency_window(zero_min);
    const fd::FrequencyWindowPartition p1 = fd::partition_frequency_window(tiny_min);

    check(!p0.subwindows.empty(), "zero-min window partition must be non-empty");
    check(p0.subwindows.size() == p1.subwindows.size(),
          "window partition count must be continuous between f_min=0 and f_min=1 Hz");
    check(p0.subwindows.front().search_min_hz >= 0.0,
          "zero-min lower guard must stay non-negative");
}

void window_partition_places_multiple_shifts_for_dense_high_frequency_band()
{
    fd::FrequencyWindowPartitionRequest high_freq{};
    high_freq.frequency_min_hz = 15.0e9;
    high_freq.frequency_max_hz = 20.0e9;
    high_freq.requested_mode_count = 48;

    const fd::FrequencyWindowPartition partition =
        fd::partition_frequency_window(high_freq);

    check(partition.subwindows.size() >= 4,
          "high-frequency window with large mode request must place multiple shifts");
    check(partition.subwindows.size() <= 16,
          "high-frequency window must still honor max_subwindow_count");
}

} // namespace

int main()
{
    window_partition_covers_requested_interval();
    window_partition_adds_guard_bands();
    window_partition_never_uses_negative_frequency();
    window_partition_is_continuous_at_zero_lower_bound();
    window_partition_places_multiple_shifts_for_dense_high_frequency_band();
    return 0;
}
