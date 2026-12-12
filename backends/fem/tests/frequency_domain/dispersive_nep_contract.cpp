#include "fullmag_fem.h"
#include "cpu/frequency_domain/dispersive_nep/frequency_window.hpp"

#include <array>
#include <cstring>
#include <iostream>

int main()
{
    using fullmag::fem::magnon_polaron::dispersive_nep::AngularFrequencyWindow;
    constexpr double lo = 3000000000.000002;
    const auto collapsed = AngularFrequencyWindow::from_hz(lo, std::nextafter(lo, 4.0e9));
    const auto normal = AngularFrequencyWindow::from_hz(1.0e9, 2.0e9);
    const auto large = AngularFrequencyWindow::from_hz(1.8e307, 2.0e307);
    if (collapsed.valid() || !normal.valid() || !large.valid() ||
        !(large.min_rad_s < large.midpoint_rad_s() && large.midpoint_rad_s() < large.max_rad_s) ||
        AngularFrequencyWindow::from_hz(1.0e307, 3.0e307).valid()) {
        std::cerr << "invalid NEP angular-frequency conversion or midpoint\n";
        return 1;
    }
    std::array<char, 4096> output{};
    const int status = fullmag_fem_magnon_polaron_probe_v1(
        "dispersive_nep_synthetic", output.data(), output.size());
    if (status != FULLMAG_FEM_OK) {
        std::cerr << output.data() << '\n';
        if (std::strstr(output.data(), "requires oneMKL PARDISO") != nullptr) return 77;
        return 1;
    }
    if (std::strstr(output.data(), "\"ok\":true") == nullptr ||
        std::strstr(output.data(), "\"max_schur_backward_error\":") == nullptr) {
        std::cerr << "unexpected dispersive NEP probe output: " << output.data() << '\n';
        return 1;
    }
    std::cout << output.data() << '\n';

    output.fill('\0');
    const int poisson_factor_reuse_status = fullmag_fem_magnon_polaron_probe_v1(
        "dispersive_nep_poisson_factor_reuse", output.data(), output.size());
    if (poisson_factor_reuse_status != FULLMAG_FEM_OK) {
        std::cerr << output.data() << '\n';
        if (std::strstr(output.data(), "requires oneMKL PARDISO") != nullptr) return 77;
        return 1;
    }
    if (std::strstr(output.data(), "\"ok\":true") == nullptr ||
        std::strstr(output.data(), "\"candidate_count\":3") == nullptr ||
        std::strstr(output.data(), "\"poisson_factorizations\":1") == nullptr ||
        std::strstr(output.data(), "\"max_potential_backward_error\":") == nullptr) {
        std::cerr << "unexpected Poisson factor reuse probe output: " << output.data() << '\n';
        return 1;
    }
    std::cout << output.data() << '\n';

    output.fill('\0');
    const int demag_synthetic_status = fullmag_fem_magnon_polaron_probe_v1(
        "dispersive_nep_bloch_demag_synthetic", output.data(), output.size());
    if (demag_synthetic_status != FULLMAG_FEM_OK) {
        std::cerr << output.data() << '\n';
        if (std::strstr(output.data(), "requires oneMKL PARDISO") != nullptr) return 77;
        return 1;
    }
    if (std::strstr(output.data(), "\"ok\":true") == nullptr ||
        std::strstr(output.data(), "\"bloch_k_rad_per_m\":[-") == nullptr ||
        std::strstr(output.data(), "\"n_phi_demag\":1") == nullptr ||
        std::strstr(output.data(), "\"max_schur_backward_error\":") == nullptr ||
        std::strstr(output.data(), "\"max_potential_backward_error\":") == nullptr ||
        std::strstr(output.data(), "\"retained_count\":2") == nullptr) {
        std::cerr << "unexpected signed-k demagnetizing NEP probe output: " << output.data() << '\n';
        return 1;
    }
    std::cout << output.data() << '\n';

    output.fill('\0');
    const int demag_blocks_status = fullmag_fem_magnon_polaron_probe_v1(
        "dispersive_nep_periodic_demag_blocks", output.data(), output.size());
    if (demag_blocks_status != FULLMAG_FEM_OK) {
        std::cerr << output.data() << '\n';
        return 1;
    }
    if (std::strstr(output.data(), "\"ok\":true") == nullptr ||
        std::strstr(output.data(), "\"periodic_axis_mask\":3") == nullptr ||
        std::strstr(output.data(), "\"phi_gauge_pin_applied\":false") == nullptr ||
        std::strstr(output.data(), "\"P_phi_hermitian_rel_error\":") == nullptr ||
        std::strstr(output.data(), "\"A_qphi_reciprocity_rel_error\":") == nullptr ||
        std::strstr(output.data(), "\"opposite_sector_conjugation_rel_error\":") == nullptr ||
        std::strstr(output.data(), "\"plus_k_P_phi_imaginary_fraction\":") == nullptr ||
        std::strstr(output.data(), "\"plus_k_A_phiq_imaginary_fraction\":") == nullptr ||
        std::strstr(output.data(), "\"plus_k_A_qphi_imaginary_fraction\":") == nullptr) {
        std::cerr << "unexpected periodic demagnetizing block probe output: " << output.data() << '\n';
        return 1;
    }
    std::cout << output.data() << '\n';

    output.fill('\0');
    const int bloch_status = fullmag_fem_magnon_polaron_probe_v1(
        "dispersive_nep_bloch_synthetic", output.data(), output.size());
    if (bloch_status != FULLMAG_FEM_OK) {
        std::cerr << output.data() << '\n';
        if (std::strstr(output.data(), "requires oneMKL PARDISO") != nullptr) return 77;
        return 1;
    }
    if (std::strstr(output.data(), "\"ok\":true") == nullptr ||
        std::strstr(output.data(), "\"bloch_k_rad_per_m\":[") == nullptr ||
        std::strstr(output.data(), "\"complex_coupling_imag\":") == nullptr ||
        std::strstr(output.data(), "\"retained_count\":2") == nullptr ||
        std::strstr(output.data(), "\"max_schur_backward_error\":") == nullptr) {
        std::cerr << "unexpected Bloch dispersive NEP probe output: " << output.data() << '\n';
        return 1;
    }
    std::cout << output.data() << '\n';

    output.fill('\0');
    const int quotient_status = fullmag_fem_magnon_polaron_probe_v1(
        "dispersive_nep_periodic_quotient", output.data(), output.size());
    if (quotient_status != FULLMAG_FEM_OK) {
        std::cerr << output.data() << '\n';
        return 1;
    }
    if (std::strstr(output.data(), "\"ok\":true") == nullptr ||
        std::strstr(output.data(), "\"rejected_unlisted_bbox_join\":true") == nullptr ||
        std::strstr(output.data(), "\"accepted_matching_parent_p1_quotients\":true") == nullptr) {
        std::cerr << "unexpected NEP periodic quotient probe output: " << output.data() << '\n';
        return 1;
    }
    std::cout << output.data() << '\n';
    return 0;
}
