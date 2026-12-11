#include "fullmag_fem.h"

#include <array>
#include <cstring>
#include <iostream>

int main()
{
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
