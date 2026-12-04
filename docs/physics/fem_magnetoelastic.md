# FEM Magnetoelastic Prescribed Strain (Mode 1 Module Note)

- Status: legacy Mode 1 prescribed-strain FEM module contract (bidirectional FEM elastodynamics, quasistatics, and coupled `(k, ω)` solvers are documented in `0700`, `0720`, and `0725`)
- Owners: fullmag-core
- Last updated: 2026-12-03
- Implementation:
  `backends/fem/cpu/mfem/interactions/magnetoelastic.hpp/.cpp`,
  `backends/fem/cpu/mfem/interactions/magnetoelastic_prescribed_strain.hpp/.cpp`,
  `backends/fem/cpu/mfem/interactions/magnetoelastic_field.hpp/.cpp`,
  `backends/fem/gpu/cuda/interactions/magnetoelastic/magnetoelastic_kernels.cu`
- Test: `backends/fem/tests/magnetoelastic_contract.cpp`
- Parent notes: `docs/physics/0700-shared-magnetoelastic-semantics.md`, `docs/physics/0720-fem-magnetoelastic-small-strain-mfem-gpu.md`

---

(fem-mel-mode1-problem-statement)=
## 1. Problem statement

This note documents the standalone FEM **Mode 1 prescribed-strain** interaction module. Given a
fixed uniform or per-node engineering-Voigt strain buffer and cubic coupling constants $(B_1, B_2)$,
the module evaluates the local magnetoelastic effective field $\mathbf{H}_{\mathrm{mel}}$ and adds
it to $\mathbf{H}_{\mathrm{eff}}$ without solving for mechanical displacement $\mathbf{u}$.

For bidirectional FEM quasistatics, elastodynamics, anisotropic crystal classes, Melcher rotational
coupling, and multi-domain `SubMesh` solves, see `docs/physics/0700-shared-magnetoelastic-semantics.md`
and `docs/physics/0720-fem-magnetoelastic-small-strain-mfem-gpu.md`.

---

(fem-mel-mode1-governing-equations)=
## 2. Governing equations

The input strain buffer uses engineering-Voigt order
$\boldsymbol{\varepsilon}_V = (\varepsilon_{11}, \varepsilon_{22}, \varepsilon_{33}, \gamma_{23}, \gamma_{13}, \gamma_{12})$
with engineering shear $\gamma_{ij} = 2\varepsilon_{ij}$ for $i \neq j$. The kernel halves the
three shear entries before computing the cubic magnetoelastic energy density and nodal effective
field:

```{math}
:label: eq-fem-mode1-field-energy
\begin{aligned}
e_{\mathrm{mel}} &= B_1\left(m_1^2 \varepsilon_{11} + m_2^2 \varepsilon_{22} + m_3^2 \varepsilon_{33}\right)
+ 2 B_2\left(m_1 m_2 \varepsilon_{12} + m_1 m_3 \varepsilon_{13} + m_2 m_3 \varepsilon_{23}\right), \\
H_{\mathrm{mel},1} &= -\frac{2 B_1 \varepsilon_{11} m_1 + 2 B_2(\varepsilon_{12} m_2 + \varepsilon_{13} m_3)}{\mu_0 M_s}, \\
E_{\mathrm{mel}} &= \sum_i e_{\mathrm{mel},i}\, w_i,
\end{aligned}
```

with cyclic permutations for $H_{\mathrm{mel},2}$ and $H_{\mathrm{mel},3}$. When nodal lumped
masses $w_i$ are available, the total energy $E_{\mathrm{mel}}$ is stored in `ctx.mel_energy` in
joules. Compared with the traceless v2 bidirectional form in `0700`, $e_{\mathrm{mel}}$ differs by
the magnetization-independent constant $+\frac{1}{3}B_1 \operatorname{tr}\boldsymbol{\varepsilon}$,
which leaves $\mathbf{H}_{\mathrm{mel}}$ unchanged at fixed strain.

---

(fem-mel-mode1-symbols-and-si-units)=
## 3. Symbols and SI units

| Symbol | Meaning | SI unit |
|---|---|---|
| $\mathbf{m}$ | reduced unit magnetization $(m_1, m_2, m_3)$ | $1$ |
| $B_1, B_2$ | cubic magnetoelastic coupling constants | $\mathrm{Pa}$ |
| $\varepsilon_{ij}$ | symmetric tensor strain components | $1$ |
| $M_s$ | saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $\mu_0$ | vacuum permeability | $\mathrm{T\,m\,A^{-1}}$ |
| $\mathbf{H}_{\mathrm{mel}}$ | magnetoelastic effective field | $\mathrm{A\,m^{-1}}$ |
| $e_{\mathrm{mel}}$ | local magnetoelastic energy density | $\mathrm{J\,m^{-3}}$ |
| $w_i$ | nodal lumped integration volume weight | $\mathrm{m^3}$ |
| $E_{\mathrm{mel}}$ | integrated magnetoelastic energy | $\mathrm{J}$ |

---

(fem-mel-mode1-assumptions-and-validity)=
## 4. Assumptions and validity

- **One-way prescribed strain only:** Strain is fixed externally; there is no mechanical PDE solve,
  no back-action stress $\boldsymbol{\sigma}^{\mathrm{mel}}$, and no mechanical boundary assembly.
- **Cubic crystal axes aligned with lab axes:** `B1` and `B2` act directly in the global Cartesian
  frame; rotated crystals and non-cubic symmetries use the v2 module documented in `0720`.
- **Active magnetic masking:** Non-magnetic nodes ($M_{s,i} = 0$) receive zero field and zero energy
  contribution.

---

(fem-mel-mode1-python-api)=
## 5. Python API

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `MagnetostrictionLaw.B1` | `float \| None` | `None` | $\mathrm{Pa}$ | required finite scalar for `"cubic"` | first cubic magnetoelastic coupling constant | FEM CPU/GPU & FDM CPU/GPU | `mechanics.laws[].b1` |
| `MagnetostrictionLaw.B2` | `float \| None` | `None` | $\mathrm{Pa}$ | required finite scalar for `"cubic"` | second cubic magnetoelastic coupling constant | FEM CPU/GPU & FDM CPU/GPU | `mechanics.laws[].b2` |
| `MechanicalLoad.strain` | `tuple[float, ...] \| None` | `None` | $1$ | 6 finite engineering-Voigt components | prescribed strain $(\varepsilon_{11},\varepsilon_{22},\varepsilon_{33},\gamma_{23},\gamma_{13},\gamma_{12})$ | FEM CPU/GPU & FDM CPU/GPU | `mechanics.loads[].strain` |

```python
# %% Stage-first FEM Mode 1 prescribed-strain setup
import fullmag as fm

study = fm.study("fem_mode1_prescribed_strain")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.objects.mesh.defaults(maximum_element_size=5e-9)

film = study.geometry(fm.Box(40e-9, 20e-9, 5e-9), name="film")
film.Ms = 800.0e3
film.Aex = 13.0e-12
film.alpha = 0.02
film.m = fm.texture.uniform(1.0, 0.0, 0.0)

# %% Lower legacy Mode 1 law and engineering-Voigt strain load
law = fm.MagnetostrictionLaw(name="cubic_law", kind="cubic", B1=3.48e5, B2=6.96e5)
load = fm.MechanicalLoad(kind="prescribed_strain", strain=(1.0e-4, 0.0, 0.0, 0.0, 0.0, 0.0))
assert law.to_ir()["b1"] == 3.48e5
assert len(load.to_ir()["strain"]) == 6
study.stages.add_run(stage_id="mode1_check", until=1.0e-12)
```

---

(fem-mel-mode1-problem-ir)=
## 6. ProblemIR

Mode 1 prescribed strain lowers to `MagnetostrictionLawIR::Cubic` (`b1`, `b2`),
`MechanicalLoadIR::PrescribedStrain` (`strain` length 6), and `EnergyTermIR::Magnetoelastic`
(`magnet`, `body`, `law`).

---

(fem-mel-mode1-round-trip-and-failure-semantics)=
## 7. Round-trip and failure semantics

- **Requested intent** preserves `(B1, B2)` and the 6-component engineering-Voigt strain vector in
  `ProblemIR`.
- **Resolved execution** lowers valid prescribed-strain studies through `resolve_fem_magnetoelastic_plan`
  to `compute_magnetoelastic_field` (CPU) or `fullmag_cuda_magnetoelastic_field_energy_blocks` (GPU).
- **Validation errors** reject non-6-component strain vectors, missing `B1`/`B2`, or non-finite values.
- **Unsupported combinations** (such as requesting mechanical displacement BCs inside a Mode 1-only
  context) fail closed at planning rather than dropping the constraint.

---

(fem-mel-mode1-discrete-realization)=
## 8. Discrete realization

`compute_magnetoelastic_field` evaluates $\mathbf{H}_{\mathrm{mel}}$ directly at FEM nodes on both
uniform and per-node strain buffers, zeros non-magnetic nodes, and integrates energy with nodal
lumped masses. `add_magnetoelastic_field` adds `h_mel_xyz` into `H_eff` without applying $\gamma$,
damping, or torque conversion. On FEM GPU, `fullmag_cuda_magnetoelastic_field_energy_blocks`
computes the identical formula in FP64 with optional energy-reduction gating.

---

(fem-mel-mode1-implementation-mapping)=
## 9. Implementation mapping

- `backends/fem/cpu/mfem/interactions/magnetoelastic_prescribed_strain.cpp` (`compute_magnetoelastic_field`):
  prescribed-strain `B1/B2` field and lumped-mass energy evaluation.
- `backends/fem/cpu/mfem/interactions/magnetoelastic_field.cpp` (`add_magnetoelastic_field`):
  additive composition into `H_eff`.
- `backends/fem/cpu/mfem/interactions/magnetoelastic.cpp`: aggregate compatibility translation unit.
- `backends/fem/gpu/cuda/interactions/magnetoelastic/magnetoelastic_kernels.cu`
  (`fullmag_cuda_magnetoelastic_field_energy_blocks`): CUDA FP64 prescribed-strain kernel.

---

(fem-mel-mode1-validation)=
## 10. Validation

- `backends/fem/tests/magnetoelastic_contract.cpp` (`fem_magnetoelastic_contract`) checks the
  `B1/B2` field formula, engineering-shear halving, lumped-mass energy integration, per-node strain
  selection, non-magnetic masking, and additive `H_eff` semantics.
- Mode 1 vs. Mode 2 hydrostatic offset ($\frac{1}{3}B_1\operatorname{tr}\boldsymbol{\varepsilon}$)
  is verified to machine precision (`2.27e-16`) in Gate `G1`
  (`examples/validation/magnetoelastic_g1_variational_fd.py`).

---

(fem-mel-mode1-limitations)=
## 11. Limitations

- This module handles one-way prescribed strain only (no mechanical displacement solve, no
  back-action stress, no interface jump).
- Use the v2 bidirectional FEM mechanics pipeline (`0720`) whenever elastic equilibrium,
  elastodynamics, non-cubic crystals, or Melcher rotational coupling are needed.

---

(fem-mel-mode1-scientific-bibliography)=
## 12. Scientific bibliography

1. C. Kittel, *Physical Theory of Ferromagnetic Domains*, Rev. Mod. Phys. **21**, 541–583 (1949),
   [doi:10.1103/RevModPhys.21.541](https://doi.org/10.1103/RevModPhys.21.541).
2. F. Vanderveken *et al.*, *Finite difference magnetoelastic simulator*, Open Res. Europe **1**, 35
   (2021), [doi:10.12688/openreseurope.13302.1](https://doi.org/10.12688/openreseurope.13302.1).

---

(fem-mel-mode1-source-code-index)=
## 13. Source-code index

| Path | Symbol | Responsibility | Evidence status |
|---|---|---|---|
| `backends/fem/cpu/mfem/interactions/magnetoelastic_prescribed_strain.cpp` | `compute_magnetoelastic_field` | FEM CPU Mode 1 `B1/B2` prescribed-strain field and lumped-mass energy evaluation. | `validated` |
| `backends/fem/cpu/mfem/interactions/magnetoelastic_field.cpp` | `add_magnetoelastic_field` | Additive composition of `h_mel_xyz` into `H_eff`. | `validated` |
| `backends/fem/gpu/cuda/interactions/magnetoelastic/magnetoelastic_kernels.cu` | `fullmag_cuda_magnetoelastic_field_energy_blocks` | FEM GPU CUDA FP64 Mode 1 field and energy kernel. | `validated` |
| `crates/fullmag-plan/src/fem.rs` | `resolve_fem_magnetoelastic_plan` | FEM Mode 1 prescribed-strain planning and capability check. | `validated` |
