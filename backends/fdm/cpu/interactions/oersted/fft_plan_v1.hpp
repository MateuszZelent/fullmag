#pragma once

#include <complex>
#include <cstddef>
#include <memory>
#include <vector>

namespace fullmag::fdm::cpu::oersted::v1::detail {

using Complex = std::complex<double>;

class Fft1dPlan {
  public:
    explicit Fft1dPlan(std::size_t size);
    Fft1dPlan(Fft1dPlan &&) noexcept = default;
    Fft1dPlan &operator=(Fft1dPlan &&) noexcept = default;
    Fft1dPlan(const Fft1dPlan &) = delete;
    Fft1dPlan &operator=(const Fft1dPlan &) = delete;

    std::size_t size() const noexcept { return size_; }
    std::size_t scratch_size() const noexcept { return scratch_size_; }

    // Thread-safe 1-D FFT using caller-supplied scratch (sized >= scratch_size()).
    void transform(Complex *data, std::vector<Complex> &scratch, bool inverse) const;

  private:
    struct Stage {
        std::size_t radix = 0;
        std::size_t low_stride = 0;   // L: product of radices before this stage
        std::size_t high_count = 0;   // R' = N / (radix * L)
        std::vector<Complex> twiddles; // [l * (radix - 1) + (t - 1)]
    };

    void forward(Complex *data, Complex *scratch) const;
    void stockham_forward(Complex *data, Complex *scratch) const;
    void bluestein_forward(Complex *data, Complex *scratch) const;

    std::size_t size_ = 0;
    std::size_t scratch_size_ = 0;
    bool use_stockham_ = false;
    std::vector<Stage> stages_;
    std::size_t convolution_size_ = 0;
    std::unique_ptr<Fft1dPlan> convolution_plan_;
    std::vector<Complex> chirp_;
    std::vector<Complex> convolution_kernel_spectrum_;
};

class Fft3dPlan {
  public:
    Fft3dPlan(std::size_t nx, std::size_t ny, std::size_t nz);
    Fft3dPlan(Fft3dPlan &&) noexcept = default;
    Fft3dPlan &operator=(Fft3dPlan &&) noexcept = default;
    Fft3dPlan(const Fft3dPlan &) = delete;
    Fft3dPlan &operator=(const Fft3dPlan &) = delete;

    // 3-D real-to-complex forward FFT:
    //   real_in: [active_nz][active_ny][active_nx] with strides (real_stride_z, real_stride_y, 1);
    //            entries outside the active box are implicitly zero-padded to [nz][ny][nx].
    //   reduced_out: [nz][ny][nx/2 + 1] contiguous with x fastest.
    void forward_r2c(const double *real_in,
                     std::size_t real_stride_y,
                     std::size_t real_stride_z,
                     std::size_t active_nx,
                     std::size_t active_ny,
                     std::size_t active_nz,
                     Complex *reduced_out) const;

    // 3-D complex-to-real inverse FFT (modifies reduced_inout in place):
    //   reduced_inout: [nz][ny][nx/2 + 1] Hermitian spectrum.
    //   real_out: [active_nz][active_ny][active_nx] with strides (real_stride_z, real_stride_y, 1),
    //             scaled by normalization (1 / (nx * ny * nz)).
    //   Throws std::runtime_error if any output is non-finite or Hermitian symmetry is violated.
    void inverse_c2r(Complex *reduced_inout,
                     std::size_t active_nx,
                     std::size_t active_ny,
                     std::size_t active_nz,
                     double normalization,
                     double *real_out,
                     std::size_t real_stride_y,
                     std::size_t real_stride_z) const;

  private:
    std::size_t reduced_index(std::size_t x,
                              std::size_t y,
                              std::size_t z) const noexcept {
        return (z * ny_ + y) * reduced_x_ + x;
    }

    std::size_t nx_ = 0;
    std::size_t ny_ = 0;
    std::size_t nz_ = 0;
    std::size_t half_x_ = 0;
    std::size_t reduced_x_ = 0;
    Fft1dPlan x_half_plan_;
    Fft1dPlan y_plan_;
    Fft1dPlan z_plan_;
    std::vector<Complex> r2c_twiddles_;
};

} // namespace fullmag::fdm::cpu::oersted::v1::detail
