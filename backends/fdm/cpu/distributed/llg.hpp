#pragma once

#include "exchange.hpp"
#include "fullmag_adaptive_step_decision.hpp"

namespace fullmag::fdm::distributed {

class DemagOperator;

struct LlgParameters {
    double alpha;  // dimensionless Gilbert damping
    double gamma0; // m/(A s), positive
    Vec3 external; // A/m, constant in time
    bool precession;
};

struct LlgMetrics {
    double exchange_energy = 0.0, zeeman_energy = 0.0, demag_energy = 0.0; // J, global
    double max_torque = 0.0, max_unit_error = 0.0; // A/m, dimensionless
    double normalized_error = 0.0, dt_next = 0.0; // dimensionless, s
};

enum class StepResult { accepted, retry, failed };

// One collective call per attempted step. Only accepted steps change state
// and time. The operator and its communicator must outlive the stepper.
class LlgStepper {
public:
    explicit LlgStepper(const ExchangeOperator& op, DemagOperator* demag = nullptr)
        : op_(op), demag_(demag) {}
    bool prepare();
    StepResult rk4(std::vector<Vec3>& state, double& time, double dt,
                   const LlgParameters& p, LlgMetrics& metrics);
    StepResult rk45(std::vector<Vec3>& state, double& time, double dt,
                    const LlgParameters& p, const fullmag::adaptive::Policy& policy,
                    double tolerance, double previous_error, bool has_previous,
                    LlgMetrics& metrics);
    // Relative tolerance uses the unprojected high-order endpoint. A bounded
    // stage-end attempt may be smaller than dt_min and cannot be retried.
    StepResult rk45_scaled(std::vector<Vec3>& state, double& time, double dt,
                    const LlgParameters& p, const fullmag::adaptive::Policy& policy,
                    double atol, double rtol, double previous_error, bool has_previous,
                    LlgMetrics& metrics, bool bounded_end = false);
private:
    bool validate(const std::vector<Vec3>& state, double time, double dt, const LlgParameters& p);
    bool rhs(const std::vector<Vec3>& state, std::uint64_t stage, const LlgParameters& p,
             std::vector<Vec3>& k, LlgMetrics* metrics);
    bool stage(const std::vector<Vec3>& origin, double dt, const double* weights, int count,
               std::vector<Vec3>& out);
    const ExchangeOperator& op_;
    DemagOperator* demag_;
    bool ready_ = false;
    std::array<std::vector<Vec3>, 7> k_;
    std::vector<Vec3> stage_, candidate_, field_, external_, demag_field_;
};

} // namespace fullmag::fdm::distributed
