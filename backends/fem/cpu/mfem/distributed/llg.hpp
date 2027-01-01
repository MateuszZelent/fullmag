#pragma once

#include "cpu/mfem/distributed/exchange.hpp"
#include "cpu/mfem/distributed/poisson.hpp"
#include "fullmag_adaptive_step_decision.hpp"

#include <array>
#include <string>

namespace fullmag::fem::distributed {

struct LlgPolicy {
    double alpha;  // Gilbert damping
    double gamma0; // m/(A s), positive
    std::array<double,3> external; // A/m, constant
    bool precession;
};

struct LlgMetrics {
    double exchange_energy = 0.0, zeeman_energy = 0.0, demag_energy = 0.0; // J, global
    double max_torque = 0.0, max_unit_error = 0.0;
    double normalized_error = 0.0, weighted_rms_error = 0.0, dt_next = 0.0;
    double max_norm_defect = 0.0, max_spin_rotation = 0.0;
};

struct AdaptiveLlgPolicy {
    fullmag::adaptive::Policy controller;
    double atol = 0.0, rtol = 0.0;
    double norm_tolerance = 0.0, max_spin_rotation = 0.0; // zero disables each guard
};

struct AdaptiveHistory {
    double previous_error = 1.0;
    bool has_previous = false;
};

enum class StepResult { accepted, retry, failed };

// State components follow ParallelExchange::active_true_dofs(). All calls
// are collective. The exchange operator must outlive the stepper.
class LlgStepper {
public:
    explicit LlgStepper(ParallelExchange &exchange) : exchange_(exchange) {}
    // Both operators must use the same spaces and outlive the stepper.
    LlgStepper(ParallelExchange &exchange, ParallelPoisson &poisson, PoissonPolicy policy = {})
        : exchange_(exchange), poisson_(&poisson), poisson_policy_(policy) {}
    bool prepare(MPI_Comm comm, std::string &error);
    // Collective fixed-state evaluation. Output components must already have
    // the local active size and must not overlap each other or the input.
    // On failure neither the output nor metrics is modified.
    bool evaluate(MPI_Comm comm, const std::array<mfem::Vector,3> &state,
        const LlgPolicy &policy, std::array<mfem::Vector,3> &effective_field,
        LlgMetrics &metrics, std::string &error);
    bool rk4(MPI_Comm comm, std::array<mfem::Vector,3> &state, double &time,
        double dt, const LlgPolicy &policy, LlgMetrics &metrics, std::string &error);
    // One collective attempt. History, state and time change only on acceptance.
    // The final flag is a qualification-only fault injection on one rank.
    StepResult rk45(MPI_Comm comm, std::array<mfem::Vector,3> &state, double &time, double dt,
        const LlgPolicy &policy, const AdaptiveLlgPolicy &adaptive,
        AdaptiveHistory &history, LlgMetrics &metrics, std::string &error,
        bool inject_endpoint_failure = false, bool bounded_end = false);
private:
    using Field = std::array<mfem::Vector,3>;
    bool stage(MPI_Comm comm, const Field &origin, double dt, const double *weights,
               int count, Field &out, std::string &error);
    bool rhs(MPI_Comm comm, const Field &state, const LlgPolicy &policy, Field &derivative,
             LlgMetrics *metrics, std::string &error);
    ParallelExchange &exchange_;
    ParallelPoisson *poisson_ = nullptr;
    PoissonPolicy poisson_policy_;
    Field full_m_;
    PoissonResult demag_;
    bool ready_ = false;
    std::array<Field,7> k_;
    Field stage_, candidate_, field_;
};
} // namespace fullmag::fem::distributed
