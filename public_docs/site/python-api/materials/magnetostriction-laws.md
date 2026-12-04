---
title: Magnetostriction Laws
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-12-03
reviewed_revision: 9a857a0afdce4c58b718f64f3a09eea3689b9b6a
---

# Magnetostriction laws

(public-docs-python-api-materials-magnetostriction-laws)=
(python-api-materials-magnetostriction-laws-problem-statement)=
## Problem statement

Magnetostriction laws define how magnetization couples to lattice strain and rotation inside a
ferromagnet. For bidirectional studies, attach `fm.MagnetoelasticCoupling` directly to a
ferromagnetic object (`film.magnetoelastic = fm.MagnetoelasticCoupling(...)`). It supports cubic,
isotropic, and four-constant hexagonal symmetry, optional `(lambda_100, lambda_111)` conversion,
Melcher rotational coupling, and explicit `stress_free` vs. `clamped` anisotropy conventions. For
legacy Mode 1 prescribed-strain scripts, `fm.MagnetostrictionLaw` remains available.

(python-api-materials-magnetostriction-laws-governing-equations)=
## Governing equations

In bidirectional mode, FullMag uses the traceless crystal-frame magnetoelastic energy density
$w_{\mathrm{mel}}(\tilde{\mathbf{m}}, \tilde{\boldsymbol{\varepsilon}})$:

- **Cubic (`"cubic"`):** $w_{\mathrm{mel}} = B_1\sum_i \tilde{\varepsilon}_{ii}(\tilde{m}_i^2 - \tfrac{1}{3}) + 2B_2(\tilde{\varepsilon}_{12}\tilde{m}_1\tilde{m}_2 + \tilde{\varepsilon}_{13}\tilde{m}_1\tilde{m}_3 + \tilde{\varepsilon}_{23}\tilde{m}_2\tilde{m}_3)$,
  with $B_1 = -\tfrac{3}{2}\lambda_{100}(C_{11} - C_{12})$ and $B_2 = -3\lambda_{111}C_{44}$.
- **Isotropic (`"isotropic"`):** $B_1 = B_2 = -3\lambda_s \mu$ (for isotropic elasticity).
- **Hexagonal (`"hexagonal"`):** four constants $(B_1, B_2, B_3, B_4)$ matching FullMag's
  basal/axial convention.

Setting `include_rotation=True` adds Melcher's $\mathcal{O}(\omega^2)$ rotational energy and
antisymmetric rotational stress $\boldsymbol{\sigma}^{\mathrm{rot}}$. Full derivations and
anisotropy renormalization $\Delta K_{c1}^{\mathrm{ms}}$ are documented in
{doc}`../../physics/interactions/magnetoelastic/index`.

(python-api-materials-magnetostriction-laws-symbols-and-si-units)=
## Symbols and SI units

- Coupling constants `B1`, `B2`, `B3`, `B4` use pascals ($\mathrm{Pa} = \mathrm{J\,m^{-3}}$).
- Saturation magnetostrictions `lambda_100`, `lambda_111`, and `lambda_s` are dimensionless ($1$).
- `name`, `kind`, `anisotropy_reference`, and boolean flags are dimensionless ($1$).

(python-api-materials-magnetostriction-laws-assumptions-and-validity)=
## Assumptions and validity

- `kind` must be `"cubic"`, `"isotropic"`, or `"hexagonal"`.
- `"cubic"` requires `(B1, B2)` or `(lambda_100, lambda_111)` (or one from each pair, never both
  `B1` and `lambda_100`). Supplying `lambda_100` or `lambda_111` requires an attached cubic or
  isotropic `.elasticity` module on the same ferromagnet during IR lowering.
- `"isotropic"` accepts only `lambda_s`; `"hexagonal"` requires all four of `B1`, `B2`, `B3`, `B4`.
- `anisotropy_reference` must be `"stress_free"` (default) or `"clamped"`.
- Deferred v2.1 flags `include_shape_rotation=True` and `include_barnett_field=True` are stored in
  IR and rejected fail-closed at planning.

(python-api-materials-magnetostriction-laws-python-api)=
## Python API

### Constructors

- Primary v2 API:
  `fm.MagnetoelasticCoupling(*, kind="cubic", name=None, B1=None, B2=None, B3=None, B4=None, lambda_100=None, lambda_111=None, lambda_s=None, include_rotation=True, include_shape_rotation=False, include_barnett_field=False, anisotropy_reference="stress_free")`
- Legacy v1 API:
  `fm.MagnetostrictionLaw(name, kind="cubic", B1=None, B2=None, B3=None, B4=None, lambda_s=None)`

### Parameters

| Python name | Type | Default | SI unit | Validation | Meaning | FEM/FDM CPU/GPU support | ProblemIR destination |
|---|---|---|---|---|---|---|---|
| `MagnetoelasticCoupling.kind` | `str` | `"cubic"` | $1$ | `"cubic"`, `"isotropic"`, or `"hexagonal"` | magnetostriction symmetry family | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.kind` |
| `MagnetoelasticCoupling.B1` | `float \| None` | `None` | $\mathrm{Pa}$ | finite; cubic (or via `lambda_100`) and hexagonal | first magnetoelastic constant $B_1$ | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.b1` (cubic), `magnetoelastic_modules[].law.b1_pa` (hexagonal) |
| `MagnetoelasticCoupling.B2` | `float \| None` | `None` | $\mathrm{Pa}$ | finite; cubic (or via `lambda_111`) and hexagonal | second magnetoelastic constant $B_2$ | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.b2` (cubic), `magnetoelastic_modules[].law.b2_pa` (hexagonal) |
| `MagnetoelasticCoupling.B3` | `float \| None` | `None` | $\mathrm{Pa}$ | finite; required for `"hexagonal"` | third hexagonal constant $B_3$ | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.b3_pa` |
| `MagnetoelasticCoupling.B4` | `float \| None` | `None` | $\mathrm{Pa}$ | finite; required for `"hexagonal"` | fourth hexagonal shear constant $B_4$ | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.b4_pa` |
| `MagnetoelasticCoupling.lambda_100` | `float \| None` | `None` | $1$ | finite; converted to `b1` via `.elasticity` | cubic $[100]$ saturation magnetostriction | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.b1` |
| `MagnetoelasticCoupling.lambda_111` | `float \| None` | `None` | $1$ | finite; converted to `b2` via `.elasticity` | cubic $[111]$ saturation magnetostriction | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.b2` |
| `MagnetoelasticCoupling.lambda_s` | `float \| None` | `None` | $1$ | finite; required for `"isotropic"` | isotropic saturation magnetostriction | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].law.lambda_s` |
| `MagnetoelasticCoupling.include_rotation` | `bool` | `True` | $1$ | boolean | enable Melcher $\mathcal{O}(\omega^2)$ rotational coupling | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].include_lattice_rotation` |
| `MagnetoelasticCoupling.anisotropy_reference` | `str` | `"stress_free"` | $1$ | `"stress_free"` or `"clamped"` | reference state for $K_{c1}$ renormalization | FDM/FEM CPU/GPU: validated (FP64) | `magnetoelastic_modules[].anisotropy_reference` |
| `MagnetostrictionLaw.name` | `str` | `required` | $1$ | non-empty | legacy law identifier | FDM/FEM CPU/GPU: legacy Mode 1 IR | `name` |
| `MagnetostrictionLaw.kind` | `str` | `"cubic"` | $1$ | `"cubic"`, `"isotropic"`, or `"hexagonal"` | legacy law family | FDM/FEM CPU/GPU: legacy Mode 1 IR | `kind` |
| `MagnetostrictionLaw.B1` | `float \| None` | `None` | $\mathrm{Pa}$ | required finite for `"cubic"` and `"hexagonal"` | first magnetoelastic coefficient | FDM/FEM CPU/GPU: legacy Mode 1 IR | `b1` (cubic), `b1_pa` (hexagonal) |
| `MagnetostrictionLaw.B2` | `float \| None` | `None` | $\mathrm{Pa}$ | required finite for `"cubic"` and `"hexagonal"` | second magnetoelastic coefficient | FDM/FEM CPU/GPU: legacy Mode 1 IR | `b2` (cubic), `b2_pa` (hexagonal) |
| `MagnetostrictionLaw.lambda_s` | `float \| None` | `None` | $1$ | required finite for `"isotropic"` | isotropic saturation magnetostriction | FDM/FEM CPU/GPU: legacy Mode 1 IR | `lambda_s` |

### Stage-first example

```python
# %% Stage-first cubic (lambda_100, lambda_111) and hexagonal MagnetoelasticCoupling
import fullmag as fm

study = fm.study("magnetostriction_v2_example")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.cell(10e-9, 10e-9, 10e-9)

film = study.geometry(fm.Box(100e-9, 40e-9, 20e-9), name="Ni_film", object_id="ni")
film.Ms = 480.0e3
film.Aex = 8.0e-12
film.alpha = 0.02
film.m = fm.texture.uniform(1.0, 0.0, 0.0)
film.elasticity = fm.Elasticity(
    symmetry="cubic",
    rho=8900.0,
    C11=254.0e9,
    C12=155.0e9,
    C44=125.0e9,
)
film.magnetoelastic = fm.MagnetoelasticCoupling(
    kind="cubic",
    lambda_100=-46.0e-6,
    lambda_111=-24.0e-6,
    include_rotation=True,
    anisotropy_reference="stress_free",
)
study.stages.add_relax(
    stage_id="eq",
    algorithm="projected_gradient_bb",
    mechanics="quasistatic",
    elastic_rtol=1.0e-10,
)

# %% Verify lazy lambda -> (B1, B2) conversion and hexagonal IR
cubic_ir = film.magnetoelastic.to_module_ir("ni", elasticity=film.elasticity)
hex_coupling = fm.MagnetoelasticCoupling(
    kind="hexagonal", B1=2.0e6, B2=-1.5e6, B3=3.0e6, B4=1.2e6
)
hex_ir = hex_coupling.to_module_ir("co")
assert abs(cubic_ir["law"]["b1"] - 6.831e6) < 1.0
assert hex_ir["law"]["b4_pa"] == 1.2e6
```

(python-api-materials-magnetostriction-laws-problem-ir)=
## ProblemIR

- `MagnetoelasticCoupling.to_module_ir(object_id, elasticity=...)` emits an
  `ObjectMagnetoelasticModuleIR` record under `magnetoelastic_modules[]` with `law`
  (`{"kind": "cubic", "name", "b1", "b2"}`, `{"kind": "isotropic", "name", "lambda_s"}`, or
  `{"kind": "hexagonal", "name", "b1_pa", "b2_pa", "b3_pa", "b4_pa"}`), `include_lattice_rotation`,
  `include_shape_rotation`, `include_barnett_gyromagnetic`, and `anisotropy_reference`.
- Legacy `MagnetostrictionLaw.to_ir()` emits the standalone `law` dictionary directly.

(python-api-materials-magnetostriction-laws-round-trip-and-failure-semantics)=
## Round-trip and failure semantics

- **Requested intent** preserves symmetry kind, coupling constants, rotational flag, and
  `anisotropy_reference` in `ProblemIR` independently of **resolved execution**.
- **Validation errors** reject unknown `kind` values, missing or conflicting parameters (such as
  setting both `B1` and `lambda_100`), non-finite numbers, or `(lambda_100, lambda_111)` on a
  ferromagnet without cubic/isotropic `.elasticity`.
- **Unsupported combinations** (such as `include_shape_rotation=True`,
  `include_barnett_field=True`, or attaching `.magnetoelastic` to a non-magnetic `SolidHandle`)
  fail closed at construction or planning.

(python-api-materials-magnetostriction-laws-discrete-realization)=
## Discrete realization

| Solver | Device | Magnetostriction law support | Qualification boundary |
|---|---|---|---|
| FDM | CPU | Cubic, isotropic, hexagonal (`B1..B4`), Melcher $\mathcal{O}(\omega^2)$ rotation, Mode 1 & Mode 2 | Validated in FP64 (`G1`–`G8`) |
| FDM | GPU | Cubic, isotropic, hexagonal (`B1..B4`), Melcher $\mathcal{O}(\omega^2)$ rotation, Mode 1 & Mode 2 | Validated in FP64 on RTX 4080 SUPER (parity $< 10^{-14}$) |
| FEM | CPU | Cubic in legacy Mode 1. Cubic, isotropic and hexagonal (`B1..B4`) with Melcher rotation in Mode 2 | Validated in FP64 (`G1`–`G8` + 4-rank MPI `G8`) |
| FEM | GPU | Cubic in legacy Mode 1. Cubic, isotropic and hexagonal (`B1..B4`) with Melcher rotation in Mode 2 | Validated in FP64 on RTX 4080 SUPER (parity $< 10^{-14}$) |

(python-api-materials-magnetostriction-laws-implementation-mapping)=
## Implementation mapping

Authoritative Python classes live in `packages/fullmag-py/src/fullmag/model/mechanics.py`
(`class MagnetoelasticCoupling`, `class MagnetostrictionLaw`), lowering to
`crates/fullmag-ir/src/mechanics.rs` (`ObjectMagnetoelasticModuleIR`, `MagnetostrictionLawIR`).

(python-api-materials-magnetostriction-laws-validation)=
## Validation

Unit tests cover cubic/isotropic/hexagonal validation and lazy `lambda_100`/`lambda_111` lowering;
variational finite-difference derivatives across all symmetries (including `B4`-only perturbation
and Melcher rotation) are verified to $< 10^{-9}$ in
`examples/validation/magnetoelastic_g1_variational_fd.py`, and `stress_free` vs. `clamped`
renormalization is verified in `examples/validation/magnetoelastic_g4_turov_shavrov_gap.py`.

(python-api-materials-magnetostriction-laws-limitations)=
## Limitations and Control Room

Higher-order nonlinear strain terms beyond linear-in-strain / quadratic-in-$\mathbf{m}$ coupling are
outside v2.0 scope. See {doc}`/frontend/capability-register` for Control Room inspector support;
all coupling laws can be authored in Python scripts.

(python-api-materials-magnetostriction-laws-scientific-bibliography)=
## Scientific bibliography

- C. Kittel, “Physical Theory of Ferromagnetic Domains,” *Reviews of Modern Physics* **21**(4),
  541–583 (1949), [doi:10.1103/RevModPhys.21.541](https://doi.org/10.1103/RevModPhys.21.541).
- W. P. Mason, “Derivation of Magnetostriction and Anisotropic Energies for Hexagonal, Tetragonal,
  and Orthorhombic Crystals,” *Physical Review* **96**(2), 302–310 (1954),
  [doi:10.1103/PhysRev.96.302](https://doi.org/10.1103/PhysRev.96.302).
- R. L. Melcher, “Rotationally Invariant Theory of Spin–Phonon Interactions in Paramagnets,”
  *Physical Review Letters* **28**(3), 165–168 (1972),
  [doi:10.1103/PhysRevLett.28.165](https://doi.org/10.1103/PhysRevLett.28.165).

(python-api-materials-magnetostriction-laws-source-code-index)=
## Source code index

| Source path | Symbol | Responsibility |
|---|---|---|
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class MagnetoelasticCoupling` | v2 cubic, isotropic, and hexagonal coupling constructor, energy check, and IR lowering |
| `packages/fullmag-py/src/fullmag/model/mechanics.py` | `class MagnetostrictionLaw` | legacy v1/v2 magnetostriction law constructor and IR lowering |
| `crates/fullmag-ir/src/mechanics.rs` | `ObjectMagnetoelasticModuleIR` | canonical Rust IR record for per-object magnetoelastic coupling |
| `crates/fullmag-ir/src/mechanics.rs` | `MagnetostrictionLawIR` | canonical Rust IR enum for cubic, isotropic, and hexagonal laws |
