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

// Optional, distinct, pre-sized local field buffers. The demagnetizing field
// includes air cells; the exchange and Zeeman fields are zero outside magnets.
struct LlgFieldComponents {
    std::vector<Vec3>* exchange = nullptr;
    std::vector<Vec3>* zeeman = nullptr;
    std::vector<Vec3>* demag = nullptr;
};

enum class StepResult { accepted, retry, failed };

// One collective call per attempted step. Only accepted steps change state
// and time. The operator and its communicator must outlive the stepper.
class LlgStepper {
public:
    explicit LlgStepper(const ExchangeOperator& op, DemagOperator* demag = nullptr)
        : op_(op), demag_(demag) {}
    bool prepare();
    // Collective same-state observation. The caller supplies a distinct,
    // pre-sized local output buffer. No state or time is advanced. On success
    // the field is in A/m and the three energies are global joules. Inactive
    // cells have zero effective field. stage and component selection must
    // agree across ranks. On failure, output buffers and metrics are unchanged.
    bool evaluate(const std::vector<Vec3>& state, std::uint64_t stage,
                  const Vec3& external, std::vector<Vec3>& effective,
                  LlgMetrics& metrics, LlgFieldComponents components = {});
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
    bool valid_state(const std::vector<Vec3>& state) const;
    bool validate(const std::vector<Vec3>& state, double time, double dt, const LlgParameters& p);
    bool fields(const std::vector<Vec3>& state, std::uint64_t stage, const Vec3& external,
                double& exchange_energy, double& zeeman_energy, double& demag_energy);
    Vec3 effective_field(std::size_t i) const;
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
