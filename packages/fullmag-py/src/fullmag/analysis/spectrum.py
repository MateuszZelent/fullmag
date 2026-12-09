"""Spectral analysis utilities for magnetization time traces.

Functions for computing FFT, power spectral density (PSD), extracting peak
frequencies, and fitting linewidths from micromagnetic simulation output.
"""

from __future__ import annotations

import numpy as np
from numpy.typing import NDArray


_SAMPLE_INTERVAL_RTOL = 1e-6


def _window_values(window: str, sample_count: int) -> NDArray[np.float64]:
    if window == "hann":
        return np.hanning(sample_count)
    if window == "hamming":
        return np.hamming(sample_count)
    if window == "blackman":
        return np.blackman(sample_count)
    if window == "none":
        return np.ones(sample_count, dtype=np.float64)
    raise ValueError("window must be one of: 'hann', 'hamming', 'blackman', 'none'")


def _prepare_uniform_trace(
    t: NDArray[np.floating],
    signal: NDArray[np.floating],
    *,
    window: str,
    discard_transient: float,
) -> tuple[float, NDArray[np.float64], NDArray[np.float64]]:
    t = np.asarray(t, dtype=np.float64)
    signal = np.asarray(signal, dtype=np.float64)
    if t.ndim != 1 or signal.ndim != 1:
        raise ValueError("time and signal arrays must be one-dimensional")
    if len(t) != len(signal):
        raise ValueError("time and signal arrays must have the same length")
    if not np.isfinite(discard_transient) or discard_transient < 0:
        raise ValueError("discard_transient must be finite and non-negative")
    if not np.all(np.isfinite(t)) or not np.all(np.isfinite(signal)):
        raise ValueError("time and signal arrays must contain only finite values")

    if discard_transient > 0:
        mask = t >= discard_transient
        t = t[mask]
        signal = signal[mask]

    if len(t) < 2:
        raise ValueError("need at least 2 data points after discarding transient")

    intervals = np.diff(t)
    if not np.all(intervals > 0):
        raise ValueError("time samples must be strictly increasing")

    dt = float(np.mean(intervals))
    time_resolution = float(np.spacing(np.max(np.abs(t))))
    if 8.0 * time_resolution >= dt:
        raise ValueError(
            "timestamp precision is too coarse to verify uniform sampling at "
            "this interval; subtract a time origin before transforming the trace"
        )
    tolerance = max(_SAMPLE_INTERVAL_RTOL * dt, 8.0 * time_resolution)
    max_deviation = float(np.max(np.abs(intervals - dt)))
    if max_deviation > tolerance:
        relative_jitter = max_deviation / dt
        raise ValueError(
            "FFT requires uniformly sampled times; maximum interval deviation "
            f"is {relative_jitter:.3g} of the mean interval (tolerance "
            f"{tolerance / dt:.3g}). Resample the trace explicitly before FFT."
        )

    weights = _window_values(window, len(signal))
    window_energy = float(np.dot(weights, weights))
    if not window_energy > 0:
        raise ValueError(
            f"window '{window}' has zero energy for {len(signal)} samples; use more samples or window='none'"
        )

    windowed = (signal - float(np.mean(signal))) * weights
    return dt, windowed, weights


def fft_from_trace(
    t: NDArray[np.floating],
    signal: NDArray[np.floating],
    *,
    window: str = "hann",
    discard_transient: float = 0.0,
) -> tuple[NDArray[np.floating], NDArray[np.complexfloating]]:
    """Compute the one-sided FFT of a time-domain signal.

    Parameters
    ----------
    t : array-like
        Time array [s].
    signal : array-like
        Signal values (e.g. mx(t), my(t)).
    window : str
        Window name: ``"hann"``, ``"hamming"``, ``"blackman"``, or ``"none"``.
        Default: ``"hann"``.
    discard_transient : float
        Discard initial time interval [s] before computing FFT.

    Notes
    -----
    The retained timestamps must be uniformly spaced. Relative deviations of
    sample intervals from their mean above ``1e-6`` (apart from floating-point
    timestamp resolution) raise ``ValueError``; irregular traces must be
    explicitly resampled before using an FFT.

    Returns
    -------
    freqs : ndarray
        Positive frequencies [Hz].
    spectrum : ndarray (complex)
        Complex FFT coefficients.
    """
    dt, windowed, _weights = _prepare_uniform_trace(
        t, signal, window=window, discard_transient=discard_transient,
    )
    n = len(windowed)
    fft_vals = np.fft.rfft(windowed)
    freqs = np.fft.rfftfreq(n, d=dt)

    return freqs, fft_vals


def psd_from_trace(
    t: NDArray[np.floating],
    signal: NDArray[np.floating],
    *,
    window: str = "hann",
    discard_transient: float = 0.0,
) -> tuple[NDArray[np.floating], NDArray[np.floating]]:
    """Compute the one-sided power spectral density (PSD).

    Parameters
    ----------
    t : array-like
        Time array [s].
    signal : array-like
        Signal values.
    window : str
        Window name: ``"hann"``, ``"hamming"``, ``"blackman"``, or ``"none"``.
        Default: ``"hann"``.
    discard_transient : float
        Discard initial time interval [s].

    Returns
    -------
    freqs : ndarray
        Positive frequencies [Hz].
    psd : ndarray
        Power spectral density [signal²/Hz].

    Notes
    -----
    The retained timestamps must be uniformly spaced. The one-sided density is
    normalized by ``sampling_frequency * sum(window**2)`` and its frequency
    integral equals the window-weighted mean-square of the demeaned trace.
    Irregularly sampled traces raise ``ValueError`` and must be explicitly
    resampled before using an FFT.
    """
    dt, windowed, weights = _prepare_uniform_trace(
        t,
        signal,
        window=window,
        discard_transient=discard_transient,
    )
    n = len(windowed)
    freqs = np.fft.rfftfreq(n, d=dt)
    fft_vals = np.fft.rfft(windowed)
    fs = 1.0 / dt
    window_energy = float(np.dot(weights, weights))
    psd = np.abs(fft_vals) ** 2 / (fs * window_energy)
    if n % 2 == 0:
        psd[1:-1] *= 2.0  # DC and Nyquist are not doubled
    else:
        psd[1:] *= 2.0  # DC is not doubled

    return freqs, psd


def peak_frequency(
    freqs: NDArray[np.floating],
    psd: NDArray[np.floating],
    *,
    fmin: float = 0.0,
    fmax: float | None = None,
) -> float:
    """Find the frequency with maximum PSD in a given range.

    Parameters
    ----------
    freqs : ndarray
        Frequency array [Hz].
    psd : ndarray
        Power spectral density.
    fmin : float
        Lower frequency bound [Hz].
    fmax : float, optional
        Upper frequency bound [Hz].  Default: Nyquist.

    Returns
    -------
    float
        Peak frequency [Hz].
    """
    freqs = np.asarray(freqs)
    psd = np.asarray(psd)
    mask = freqs >= fmin
    if fmax is not None:
        mask &= freqs <= fmax
    if not np.any(mask):
        raise ValueError(f"no frequencies in range [{fmin}, {fmax}]")
    idx = np.argmax(psd[mask])
    return float(freqs[mask][idx])


def linewidth_lorentzian(
    freqs: NDArray[np.floating],
    psd: NDArray[np.floating],
    *,
    f_center: float | None = None,
    fmin: float = 0.0,
    fmax: float | None = None,
) -> dict[str, float]:
    """Estimate linewidth by half-maximum width crossing.

    .. deprecated::
        This function is a simple half-max estimator, not a proper Lorentzian
        fit.  Use :func:`fullmag.analysis.fitting.fit_lorentzian_linewidth`
        for production measurements, or
        :func:`fullmag.analysis.fitting.linewidth_halfmax` as a named
        replacement for this estimator.

    Parameters
    ----------
    freqs : ndarray
        Frequency array [Hz].
    psd : ndarray
        Power spectral density.
    f_center : float, optional
        Center frequency [Hz].  If None, uses peak_frequency.
    fmin, fmax : float
        Frequency range for fitting.

    Returns
    -------
    dict
        ``{"f_center": float, "fwhm": float, "peak_power": float}``
    """
    import warnings
    warnings.warn(
        "linewidth_lorentzian is a half-max estimator, not a Lorentzian fit. "
        "Use fullmag.analysis.fitting.fit_lorentzian_linewidth for production use.",
        DeprecationWarning,
        stacklevel=2,
    )
    freqs = np.asarray(freqs)
    psd = np.asarray(psd)

    mask = freqs >= fmin
    if fmax is not None:
        mask &= freqs <= fmax
    f_sel = freqs[mask]
    p_sel = psd[mask]

    if f_center is None:
        f_center = float(f_sel[np.argmax(p_sel)])

    peak_power = float(np.max(p_sel))
    half_max = peak_power / 2.0

    # Find indices where PSD crosses half-max
    above = p_sel >= half_max
    if not np.any(above):
        return {"f_center": f_center, "fwhm": 0.0, "peak_power": peak_power}

    indices = np.where(above)[0]
    f_low = float(f_sel[indices[0]])
    f_high = float(f_sel[indices[-1]])
    fwhm = f_high - f_low

    return {"f_center": f_center, "fwhm": fwhm, "peak_power": peak_power}
