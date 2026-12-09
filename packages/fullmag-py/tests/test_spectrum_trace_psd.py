import numpy as np
import pytest

from fullmag.analysis.spectrum import fft_from_trace, psd_from_trace


@pytest.mark.parametrize("window", ["hann", "hamming", "blackman", "none"])
def test_windowed_psd_integrates_bin_centered_sinusoid_variance(window: str) -> None:
    sample_count = 4096
    sample_rate_hz = 8.0e9
    t = np.arange(sample_count, dtype=np.float64) / sample_rate_hz
    signal = 2.75 + np.sin(2.0 * np.pi * 64 * np.arange(sample_count) / sample_count)

    freqs, psd = psd_from_trace(t, signal, window=window)

    df = freqs[1] - freqs[0]
    assert np.sum(psd) * df == pytest.approx(0.5, abs=1.0e-3)


def test_psd_uses_the_retained_samples_after_transient_discard() -> None:
    sample_count = 256
    sample_rate_hz = 2.0e9
    t = np.arange(sample_count, dtype=np.float64) / sample_rate_hz
    signal = np.sin(2.0 * np.pi * 23 * np.arange(sample_count) / sample_count)
    discard_at = 40 / sample_rate_hz
    mask = t >= discard_at

    trimmed_freqs, trimmed_psd = psd_from_trace(t[mask], signal[mask], window="hamming")
    discarded_freqs, discarded_psd = psd_from_trace(
        t,
        signal,
        window="hamming",
        discard_transient=discard_at,
    )

    np.testing.assert_array_equal(discarded_freqs, trimmed_freqs)
    np.testing.assert_allclose(discarded_psd, trimmed_psd, rtol=0.0, atol=0.0)


def test_fft_accepts_roundoff_sized_timestamp_jitter() -> None:
    sample_count = 128
    dt = 1.0e-12
    t = 1.0e-3 + np.arange(sample_count, dtype=np.float64) * dt
    signal = np.sin(2.0 * np.pi * 7 * np.arange(sample_count) / sample_count)

    freqs, _ = fft_from_trace(t, signal)

    assert freqs[-1] == pytest.approx(0.5 / dt, rel=1.0e-6)


def test_fft_rejects_jittered_sampling_instead_of_using_mean_interval() -> None:
    sample_count = 128
    dt = 1.0e-9
    intervals = dt * (1.0 + 1.0e-3 * np.sin(np.arange(sample_count - 1)))
    t = np.concatenate(([0.0], np.cumsum(intervals)))
    signal = np.sin(2.0 * np.pi * 1.0e8 * t)

    with pytest.raises(ValueError, match="uniformly sampled"):
        fft_from_trace(t, signal)
    with pytest.raises(ValueError, match="uniformly sampled"):
        psd_from_trace(t, signal)


def test_psd_rejects_unknown_and_zero_energy_windows() -> None:
    t = np.arange(2, dtype=np.float64)
    signal = np.array([0.0, 1.0])

    with pytest.raises(ValueError, match="window must be one of"):
        psd_from_trace(t, signal, window="flat-top")
    with pytest.raises(ValueError, match="zero energy"):
        psd_from_trace(t, signal, window="hann")


def test_fft_rejects_timestamp_precision_too_coarse_for_sampling_interval() -> None:
    sample_count = 128
    dt = 2.0e-8
    t = 1.0e8 + np.arange(sample_count, dtype=np.float64) * dt
    signal = np.sin(2.0 * np.pi * 3 * np.arange(sample_count) / sample_count)

    with pytest.raises(ValueError, match="timestamp precision is too coarse"):
        fft_from_trace(t, signal)
