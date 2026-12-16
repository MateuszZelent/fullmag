# Zmarszczki 2D vdW ($\mathrm{Cr}_2\mathrm{Ge}_2\mathrm{Te}_6$) z PBC, anizotropową wymianą, termodynamiką LLB i dual-pass MFM — Plan Implementacji Numerycznej

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Wdrożyć w FullMagu wszystkie pięć brakujących podzespołów z audytu [`2026-12-16-strained-vdw-cgt-wrinkle-capability-audit.md`](../../audits/2026-12-16-strained-vdw-cgt-wrinkle-capability-audit.md) — powłoki normal-offset z PBC+T0+, przestrzenne `Dind`, krzywoliniowy tensor wymiany vdW ($A_\parallel, A_\perp$), termodynamikę $T/T_c(\mathbf{r})$ (Callen–Callen + bezosobliwościowe LLB) oraz dual-pass MFM po zakrzywionej topografii z polem zwrotnym igły — tak aby w jednej periodycznej komórce odtworzyć pełny eksperyment O’Neill *et al.* (*ACS Nano* 2023).

**Architecture:** Architektura opiera się ściśle na wspólnym `ProblemIR` (Python DSL $\to$ Rust `fullmag-ir` / `fullmag-plan` $\to$ natywne backendy FEM MFEM/CUDA oraz FDM Rust/CUDA) bez duplikowania drzew modeli w UI ani łamania istniejącego kontraktu `1060` dla krzywolinijnego PMA/iDMI. W FEM `A(r)` i zmienne `D(r)` montują się w hoście do istniejących struktur CSR bez zmian w kernelach SpMV CUDA, w FDM `A(r)` realizuje zachowawczy szablon 18-sąsiadowy FP64 ze szwami PBC, natomiast termodynamika Poziomu 4A/4B dzieli spójną granicę $M_s \ge 0$ i bezosobliwościowe pole podłużne Brillouina–Landaua na wszystkich 4 torach.

**Tech Stack:** Python 3.12 (`packages/fullmag-py`, `gmsh`, `numpy`, `scipy`, `pytest`), Rust (`crates/fullmag-ir`, `crates/fullmag-plan`, `crates/fullmag-engine`, `crates/fullmag-fem-sys`), C++20 / MFEM / CUDA FP64 (`backends/fem/`, `backends/fdm/`), OpenAPI v2 + TypeScript / React / Control Room UI (`apps/control-room/`).

**Spec:** [`docs/physics/1070-strained-vdw-curvilinear-shells-thermodynamics-llb-and-mfm.md`](../../physics/1070-strained-vdw-curvilinear-shells-thermodynamics-llb-and-mfm.md) oraz [`docs/audits/2026-12-16-strained-vdw-cgt-wrinkle-capability-audit.md`](../../audits/2026-12-16-strained-vdw-cgt-wrinkle-capability-audit.md).

## Global Constraints

- **Izolacja worktree i zakaz in-tree `<worktree>/target` (`AGENTS.md`):** Każde zadanie realizuj w zarejestrowanym worktree (`fullmag_storage.py register`); budowanie i uruchamianie testów Rust/C++/CUDA wykonuj wyłącznie w przypisanej grupie Docker Compose (`just docker-dev`) lub przez `fullmag_storage.py run`, nigdy hostowym `cargo` zapisującym do `<repo>/target`.
- **Zero cichego fallbacku GPU $\to$ CPU i wymuszone FP64:** Tory `fdm_gpu` i `fem_gpu` przy PBC, krzywoliniowym DMI/wymianie oraz LLB muszą pracować wyłącznie w podwójnej precyzji (`FP64`) na GPU; `FP32` oraz niekompatybilne kombinacje muszą zwracać jawny błąd fail-closed przed startem integratora.
- **Zgodność kontraktu naukowego:** Każda zmiana semantyki wymaga utrzymania spójności z notą `1070` (i jej `.source-map.json`), walidatorem `validate_scientific_docs.py` oraz wykonywalną wyrocznią `scripts/test_strained_vdw_wrinkle_physics_analytics.py`.
- **Język i higiena interfejsu:** Nazwy typów, metod, funkcji i komunikaty commitów po angielsku; opisy planu i dokumentacja po polsku; wszystkie kontrolki UI zgodnie z `apps/control-room` Resource-First i jednym szablonem Inspectorów.

## Review Focus

1. **Samoprzecięcie ogniskowe powłoki `WrinkleShell` ($\frac{h}{2}\max|\kappa_{1,2}| \ge 1$) na ostrych grzbietach:** Zbyt mały promień krzywizny względem grubości $h$ odwraca orientację jakobianu $\det\mathbf{J} < 0$ i psuje siatkę `tet4`/normalne — *przypięte do Task 1 (`test_wrinkle_shell_rejects_focal_singularity`)*.
2. **Utrata monotoniczności 18-sąsiadowego operatora FDM na stromych zboczach przy $A_\parallel / A_\perp \gg 1$:** Gdy $A_{aa} < \sum_{b\neq a}|A_{ab}|\Delta_a/\Delta_b$, ujemne wagi osiowe mogą destabilizować mody Nyquista, podczas gdy `FEM` $K_A$ pozostaje bezwarunkowo SPD/PSD — *przypięte do Task 3 (`test_fdm_18neighbor_monotonicity_diagnostic_and_fem_psd`)*.
3. **Dzielenie przez zero $1/M_s$ na węzłach i wokselach paramagnetycznych ($M_s = 0$) w Poziomie 4A:** Rozluźnienie bramki `Ms > 0` na `Ms >= 0` bez maskowania projekcji pola $\mathbf{H}_{\mathrm{eff}} = -\mathbf{R}/(\mu_0 M_s V)$ i redukcji obserwabli daje `NaN` — *przypięte do Task 4 (`test_paramagnetic_mask_zero_ms_produces_zero_torque_no_nan`)*.
4. **Osobliwość $1/m^2$ oraz $1/(T - T_c(\mathbf{r}))$ w LLB dokładnie na przestrzennej izotermie Curie $T_c(\mathbf{r}) = T$ na zboczu zmarszczki:** Konieczne jest tożsamościowe zerowanie $(\alpha_\parallel - \alpha_\perp) \equiv 0$ dla $T \ge T_c$ i gładka funkcja podłużna Brillouina–Landaua bez dzielenia przez $(T - T_c)$ — *przypięte do Task 5 (`test_llb_crossing_spatial_curie_isotherm_zero_singularity`)*.
5. **Kolizja płaskiego skanu MFM ze zmarszczką $50\text{–}130\,\mathrm{nm}$ oraz szum różniczkowania siatki $P_1$ airboxa:** Stała płaszczyzna $z = \mathrm{const}$ przecina fałdę lub zawyża dystans nad skrzydłami, a dwukrotne numeryczne różniczkowanie gradientu siatki $P_1$ daje nieciągłości między czworościanami — *przypięte do Task 6 (`test_mfm_terrain_following_analytical_derivatives_pbc`)*.

---

## Mapa Struktury Plików (File Structure)

- **Warstwa Python DSL i analiza (`packages/fullmag-py/`):**
  - Modify: `packages/fullmag-py/src/fullmag/model/geometry.py` — klasa `WrinkleShell` (i helper kinematyki normal-offset + `kirchhoff_love_strain_field`).
  - Modify: `packages/fullmag-py/src/fullmag/meshing/_gmsh_occ.py` — budowa periodycznych brył powłokowych i warunek zgodności przekrojów na końcach PBC.
  - Modify: `packages/fullmag-py/src/fullmag/model/structure.py`, `packages/fullmag-py/src/fullmag/model/energy.py`, `packages/fullmag-py/src/fullmag/model/dynamics.py`, `packages/fullmag-py/src/fullmag/world.py` — `Material.A_perp`, `Material.Tc_field`, `StrainThermodynamicLaw`, `LLBDynamics` (`study.llb`), `DipolarTipField`.
  - Create: `packages/fullmag-py/src/fullmag/analysis/mfm.py` i Modify: `packages/fullmag-py/src/fullmag/analysis/__init__.py` — `compute_mfm_lift_scan`.
- **Warstwa IR i Planner Rust (`crates/fullmag-ir/`, `crates/fullmag-plan/`):**
  - Modify: `crates/fullmag-ir/src/model.rs`, `crates/fullmag-ir/src/plan.rs`, `crates/fullmag-ir/src/study.rs`, `crates/fullmag-ir/src/validation.rs` — pola `exchange_stiffness_perp`, `a_perp_field`, `curie_temperature_field`, wariant `DynamicsIR::Llb`, bramka `cuda_heterogeneous_material_error`.
  - Modify: `crates/fullmag-plan/src/boundary_geometry.rs`, `crates/fullmag-plan/src/fdm.rs`, `crates/fullmag-plan/src/fem.rs`, `crates/fullmag-plan/src/validate.rs` — szwy PBC dla `T0+`, rozwiązywanie przestrzenne `Dind`, `A_perp` i `Tc`, rozluźnienie `Ms >= 0` w trybie termodynamicznym, obniżanie planu LLB.
- **Natywne backendy FEM i FDM (`backends/fem/`, `backends/fdm/`, `crates/fullmag-engine/`):**
  - Modify: `backends/fem/core/fem_material_fields.cpp`, `backends/fem/cpu/mfem/interactions/exchange_operator.cpp`, `backends/fem/gpu/cuda/...`, `backends/fem/cpu/mfem/integrators/`, `crates/fullmag-engine/src/fdm/cpu/fields/exchange.rs`, `backends/fdm/gpu/cuda/interactions/`.
- **Kontrakty UI i testy walidacyjne (`apps/control-room/`, `tests/physics/`):**
  - Modify: schemat OpenAPI v2, `apps/control-room/src/modules/inspector/`, `apps/control-room/src/modules/analysis/`.
  - Create: `tests/physics/strained_vdw_cgt_wrinkle/` (zestaw wieloskalowych scenariuszy O’Neill *et al.*).

---

### Task 1: Powłoka normal-offset `WrinkleShell`, kinematyka odkształcenia oraz szwy PBC dla `T0+`

**Files:**
- Modify: `packages/fullmag-py/src/fullmag/model/geometry.py` (dodaj `class WrinkleShell` obok `SinWaveguide`)
- Modify: `packages/fullmag-py/src/fullmag/meshing/_gmsh_occ.py` (periodyczne generowanie siatki `tet4` dla gładkiej powłoki normal-offset)
- Modify: `crates/fullmag-ir/src/model.rs`, `crates/fullmag-plan/src/boundary_geometry.rs`, `crates/fullmag-plan/src/fdm.rs:3113`
- Test: `packages/fullmag-py/tests/test_wrinkle_shell_geometry.py`, `crates/fullmag-plan/src/tests.rs`

**Interfaces:**
- Consumes: `GeometryOps`, `field_expr.v1`, `compute_boundary_geometry`, `_configure_axis_periodic_surfaces`.
- Produces: `WrinkleShell(width, period_y, thickness, profile, membrane_strain=0.0, c13_over_c33=0.25, name="wrinkle_shell")`, metoda `WrinkleShell.kirchhoff_love_strain_field()`, `GeometryEntryIR::WrinkleShell`.

- [ ] **Step 1: Write the failing tests (Python + Rust planner)**

```python
# packages/fullmag-py/tests/test_wrinkle_shell_geometry.py
import pytest
import fullmag as fm

def test_wrinkle_shell_rejects_focal_singularity():
    with pytest.raises(ValueError, match="focal_singularity"):
        fm.WrinkleShell(
            width=200e-9,
            period_y=40e-9,
            thickness=25e-9,
            profile="50e-9 * exp(-(x*x)/(2*(20e-9)**2))",
        )

def test_wrinkle_shell_cgt_outer_crest_tensile_strain():
    shell = fm.WrinkleShell(
        width=600e-9,
        period_y=80e-9,
        thickness=25e-9,
        profile="50e-9 * exp(-(x*x)/(2*(175e-9)**2))",
        membrane_strain=0.0025,
    )
    eps_top = shell.evaluate_strain(0.0, 0.0, 50e-9 + 12.5e-9)
    assert 0.013 <= eps_top <= 0.025
```

- [ ] **Step 2: Run tests to verify failure**
  Run inside Docker dev container: `pytest packages/fullmag-py/tests/test_wrinkle_shell_geometry.py -v` -> Expected: FAIL (`AttributeError: module 'fullmag' has no attribute 'WrinkleShell'`).

- [ ] **Step 3: Implement `WrinkleShell` in `geometry.py`, OCC periodic shell builder in `_gmsh_occ.py`, and periodic seam wrapping in `boundary_geometry.rs`**
  - W `geometry.py`: zaimplementuj walidację $\frac{h}{2}\max|\kappa| < 1$ w oparciu o dokładne wyrażenia równania {eq}`eq-vdw-shell-offset-map` i `kirchhoff_love_strain_field` według {eq}`eq-vdw-kirchhoff-love-strain`.
  - W `_gmsh_occ.py`: dodaj budowę bryły między górną i dolną powierzchnią normal-offset (z identycznymi płaskimi końcami na $y_{\min}, y_{\max}$ lub $x_{\min}/x_{\max}$ pod `_configure_axis_periodic_surfaces`).
  - W `boundary_geometry.rs` oraz `fdm.rs`: owiń indeksy sąsiadów przy wyliczaniu apertur $f_{i\to j}$ wzdłuż periodycznych osi PBC i usuń blokadę `boundary_correction` vs PBC dla trybu `T0`.

- [ ] **Step 4: Run tests to verify pass**
  Run: `pytest packages/fullmag-py/tests/test_wrinkle_shell_geometry.py -v` oraz `fullmag_storage.py run -- cargo test -p fullmag-plan boundary_geometry_periodic` -> Expected: PASS.

- [ ] **Step 5: Commit**
  ```bash
  git add packages/fullmag-py/src/fullmag/model/geometry.py packages/fullmag-py/src/fullmag/meshing/_gmsh_occ.py crates/fullmag-ir/src/model.rs crates/fullmag-plan/src/boundary_geometry.rs crates/fullmag-plan/src/fdm.rs packages/fullmag-py/tests/test_wrinkle_shell_geometry.py crates/fullmag-plan/src/tests.rs
  git commit -m "feat(geometry): add normal-offset WrinkleShell and periodic T0+ seam wrapping"
  ```

---

### Task 2: Pełne rozwiązywanie przestrzennego `Dind` (`fm.fields.function` / `sampled`) oraz zdjęcie blokady `dmi_variable_exchange` w FP64

**Files:**
- Modify: `crates/fullmag-plan/src/fem.rs:4566` (rozwiązywanie `MaterialParameterNameIR::Dind` przez `resolve_spatial_parameter_for_owners`)
- Modify: `crates/fullmag-plan/src/fdm.rs:4918` (przekazanie `dind_field` do wektora Bond-Moriya $\mathbf{d}_i = D_i \hat{\mathbf{n}}_i$ zamiast odrzucenia w `fdm_spatial_material_field_names`)
- Modify: `crates/fullmag-ir/src/plan.rs:1541` (zezwolenie na `dmi_variable_exchange` na `FDM CUDA` gdy `precision == Double`)
- Modify: `backends/fdm/gpu/cuda/interactions/dmi_bond_moriya.cuh` (odczyt tablicy `dmi_d{x,y,z}` ze skalowanym $D_i$ i zmiennego `a_field`)
- Test: `crates/fullmag-plan/src/tests.rs`, `backends/fem/tests/curvilinear_dmi_contract.cpp`, `backends/fdm/tests/curvilinear_dmi_cuda_runtime.cpp`

**Interfaces:**
- Consumes: `resolve_spatial_parameter_for_owners`, `bond_moriya_dmi_residual_fp64`, `build_gpu_dmi_csr_from_mfem`.
- Produces: pełna obsługa `body.Dind = fm.fields.function(...)` i `Aex = fm.fields.function(...)` równolegle na FEM i FDM CPU/GPU FP64.

- [ ] **Step 1: Write failing planner and backend parity tests**
  Dodaj testy w `crates/fullmag-plan/src/tests.rs` sprawdzające: (1) rozwiązanie funkcji `Dind` do `FemPlanIR.dind_field`; (2) wyliczenie `dmi_vector_field[i] = dind[i] * n_hat[i]` w `FdmPlanIR`; (3) dopuszczenie `dmi_variable_exchange` w `ExecutionPrecision::Double` i odrzucenie w `ExecutionPrecision::Single`.

- [ ] **Step 2: Run planner tests to verify failure**
  Run: `fullmag_storage.py run -- cargo test -p fullmag-plan dind_function_field` -> Expected: FAIL (`dind_field is None` na FEM, `unsupported` na FDM).

- [ ] **Step 3: Implement spatial `Dind` resolution and FP64 gate lift**
  - W `fem.rs` obok bloków `Ku1`/`Ku2` dodaj `resolve_spatial_parameter_for_owners(..., MaterialParameterNameIR::Dind, ...)` i zapisz do `material.dind_field`.
  - W `fdm.rs` rozwiąż `Dind` do wektora komórkowego `dind_values` i mnóż znormalizowaną normalną przez `dind_values[cell]` podczas budowy `dmi_vector_field`, usuwając `dind_field` z odrzuceń `fdm_spatial_material_field_names` dla FP64.
  - W `plan.rs :: cuda_heterogeneous_material_error` dopuść `has_dmi && variable_exchange` przy `self.precision == ExecutionPrecision::Double` (zachowując blokadę FP32).

- [ ] **Step 4: Run Rust planner & Docker CUDA contract tests**
  Run w `just docker-dev`: testy `curvilinear_dmi_contract` i `curvilinear_dmi_cuda_runtime` -> Expected: PASS (`rel_err < 1e-12`, zero błędów `compute-sanitizer`).

- [ ] **Step 5: Commit**
  ```bash
  git add crates/fullmag-plan/src/fem.rs crates/fullmag-plan/src/fdm.rs crates/fullmag-ir/src/plan.rs crates/fullmag-plan/src/tests.rs backends/fdm/gpu/cuda/interactions/dmi_bond_moriya.cuh
  git commit -m "feat(dmi): resolve spatial Dind fields across FEM and FP64 FDM Bond-Moriya"
  ```

---

### Task 3: Krzywoliniowa anizotropowa wymiana warstwowa vdW ($A_\parallel, A_\perp$) w FEM CSR i 18-sąsiadowym FDM

**Files:**
- Modify: `packages/fullmag-py/src/fullmag/model/structure.py`, `crates/fullmag-ir/src/model.rs`, `crates/fullmag-ir/src/plan.rs`
- Modify: `crates/fullmag-plan/src/fem.rs`, `crates/fullmag-plan/src/fdm.rs`
- Modify: `backends/fem/cpu/mfem/interactions/exchange_operator.cpp` (`initialize_exchange_operator_mfem`: montaż $(K_A)_{ij}$ dla $\mathbf{A}(\mathbf{r})$)
- Modify: `crates/fullmag-engine/src/fdm/cpu/fields/exchange.rs`, `backends/fdm/gpu/cuda/interactions/exchange_fp64.cu` (18-sąsiadowy szablon + flaga diagnostyczna warunku monotoniczności)
- Test: `tests/physics/test_vdw_anisotropic_exchange_parity.py`, `backends/fem/tests/exchange_vdw_contract.cpp`

**Interfaces:**
- Consumes: `anisotropy_axis_field` / `surface_normal`, `initialize_exchange_operator_mfem`.
- Produces: `Material.A_perp`, `MaterialIR.exchange_stiffness_perp`, `MaterialIR.a_perp_field`, zachowawcze operatory {eq}`eq-vdw-fem-stiffness-assembly` i {eq}`eq-vdw-fdm-18neighbor-stencil`.

- [ ] **Step 1: Write failing FEM `tet4` & FDM 18-neighbor tests on $45^\circ$ tilted vdW ridge**
  Test porównuje energię i pole dla fali spinowej wzdłuż normalnej $\hat{\mathbf{n}} = (1,0,1)/\sqrt{2}$ przy $A_\parallel = 10 A_\perp$ (wymagana sztywność efektywna $A_\perp$, a nie $(A_\parallel + A_\perp)/2$) oraz weryfikuje próg monotoniczności $A_{aa} \ge \sum_{b\neq a}|A_{ab}|\Delta_a/\Delta_b$ na stromych ścianach.

- [ ] **Step 2: Run test to verify failure**
  Expected: FAIL (`A_perp` nieobsługiwane / błąd > 400% na nachylonej warstwie).

- [ ] **Step 3: Implement `A_perp` in DSL/IR/Planners, FEM MFEM `MatrixCoefficient`, and FDM 18-neighbor CUDA/CPU kernels**
  - W FEM: użyj `mfem::MatrixCoefficient` dla $\mathbf{A}(\mathbf{x}_q)$ w `mfem::DiffusionIntegrator` wewnątrz `initialize_exchange_operator_mfem`. Macierz rzadka CSR na GPU zachowuje identyczny wzorzec i te same kernele SpMV!
  - W FDM CPU/CUDA FP64: dołóż 12 wiązań przekątnych ściennych zgodnie z równaniem {eq}`eq-vdw-fdm-18neighbor-stencil`, przy czym `FdmPlanIR` w trybie `strict` ostrzega lub wymaga FEM przy niespełnieniu progu monotoniczności.

- [ ] **Step 4: Verify 4-lane parity and `pytest` against reference `scripts/test_strained_vdw_wrinkle_physics_analytics.py`**
  Run w `just docker-dev`: `exchange_vdw_contract` + `test_vdw_anisotropic_exchange_parity.py` -> Expected: PASS (`rel_err < 1e-11` CPU vs GPU).

- [ ] **Step 5: Commit**
  ```bash
  git add packages/fullmag-py/src/fullmag/model/structure.py crates/fullmag-ir/ crates/fullmag-plan/ backends/fem/cpu/mfem/interactions/exchange_operator.cpp crates/fullmag-engine/src/fdm/cpu/fields/exchange.rs backends/fdm/gpu/cuda/interactions/exchange_fp64.cu backends/fem/tests/ tests/physics/
  git commit -m "feat(exchange): add curvilinear vdW anisotropic exchange tensor across FEM and 18-neighbor FDM"
  ```

---

### Task 4: `StrainThermodynamicLaw`, skalowanie Callena–Callena i maska paramagnetyczna ($M_s \ge 0$)

**Files:**
- Modify: `packages/fullmag-py/src/fullmag/model/structure.py`, `packages/fullmag-py/src/fullmag/world.py` (`StrainThermodynamicLaw`, `Material.Tc_field`, `study.thermodynamics.scaling`)
- Modify: `crates/fullmag-ir/src/model.rs`, `crates/fullmag-plan/src/fem.rs`, `crates/fullmag-plan/src/fdm.rs`
- Modify: `backends/fem/core/fem_material_fields.cpp` (`validate_material_fields`: `allow_zero = true` gdy włączono maskę PM + bezpieczne zerowanie pól/momentów w `H_eff` i redukcjach obserwabli przy `Ms_i == 0`)
- Modify: `crates/fullmag-engine/src/fdm/cpu/`, `backends/fdm/gpu/cuda/` (maskowanie wokseli `Ms_i == 0` w jądrach wymiany, DMI, anizotropii i LLG)
- Test: `tests/physics/test_paramagnetic_mask_callen_callen.py`

**Interfaces:**
- Consumes: `WrinkleShell.kirchhoff_love_strain_field`, `callen_callen_scaling_and_paramagnetic_mask` contract.
- Produces: `StrainThermodynamicLaw(tc0_k, nu_a=1.8, nu_k=3.0, nu_d=1.8, kuzmin_s=1.6, kuzmin_beta=0.36)`, zmaterializowane `ms_field >= 0`, `a_field`, `ku1_field`, `dind_field` oraz opcjonalne liniowe tło $\mathbf{M}_{\mathrm{PM}} = \chi_{\mathrm{PM}}\mathbf{H}_{\mathrm{ext}}$.

- [ ] **Step 1: Write failing test `test_paramagnetic_mask_zero_ms_produces_zero_torque_no_nan`**
  Testuje obiekt 3D gdzie w połowie komórek/węzłów $T > T_c(\mathbf{r}) \implies M_s = 0$, weryfikując że `relax` i `run` nie zgłaszają błędu walidacji, zwracają dokładnie $\mathbf{H}_{\mathrm{eff}} = \mathbf{0}$ i zero `NaN`/`Inf` na poddomenie PM, a średnie obserwable raportują wprost wagi momentowe i objętościowe.

- [ ] **Step 2: Run test to verify failure**
  Expected: FAIL (`material field 'Ms_field' contains invalid value 0.0`).

- [ ] **Step 3: Implement thermodynamic rescaling in planner & zero-Ms-safe guards across all 4 backends**

- [ ] **Step 4: Run verification tests in Docker dev**
  Expected: PASS na wszystkich 4 torach (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`).

- [ ] **Step 5: Commit**
  ```bash
  git add packages/fullmag-py/ crates/fullmag-ir/ crates/fullmag-plan/ backends/fem/core/fem_material_fields.cpp crates/fullmag-engine/ backends/fdm/ tests/physics/test_paramagnetic_mask_callen_callen.py
  git commit -m "feat(thermodynamics): add Callen-Callen strain rescaling and zero-Ms paramagnetic masking"
  ```

---

### Task 5: Bezosobliwościowy ciągły solver Landaua–Lifshitza–Blocha (LLB) na 4 torach FP64

**Files:**
- Modify: `packages/fullmag-py/src/fullmag/model/dynamics.py`, `packages/fullmag-py/src/fullmag/world.py` (`class LLBDynamics`, `study.llb`)
- Modify: `crates/fullmag-ir/src/study.rs`, `crates/fullmag-plan/src/fdm.rs`, `crates/fullmag-plan/src/fem.rs`
- Create/Modify: `crates/fullmag-engine/src/fdm/cpu/llb.rs`, `backends/fdm/gpu/cuda/integrators/llb_heun_fp64.cu`, `backends/fem/cpu/mfem/integrators/llb_integrator.cpp`, `backends/fem/gpu/cuda/integrators/rk/rk_llb_fp64.cu`
- Test: `tests/physics/test_llb_curie_isotherm_and_curie_weiss.py`, `backends/fem/tests/llb_cuda_contract.cpp`

**Interfaces:**
- Consumes: równań {eq}`eq-vdw-llb-pde-decomposition`, {eq}`eq-vdw-llb-brillouin-field`, {eq}`eq-vdw-llb-stochastic-fdt`.
- Produces: dynamiczny integrator $\mathbb{R}^3$ bez rzutowania $\|\mathbf{m}\|=1$, z gładką funkcją odwrotną Brillouina $B_S^{-1}(m)/m$ (rozwinięcie Taylora dla $m < 10^{-4}$ + Newton–Raphson dla $m \ge 10^{-4}$), równoległym tłumieniem bez osobliwości powyżej $T_c$ oraz szumem FDT.

- [ ] **Step 1: Write failing test `test_llb_crossing_spatial_curie_isotherm_zero_singularity`**
  Sprawdza relaksację LLB na zmarszczce w $T = 100\,\mathrm{K}$ ($T_c(x) \in [61\,\mathrm{K}, 260\,\mathrm{K}]$) z jednym punktem trafiającym dokładnie w $T_c(x_0) = 100.0\,\mathrm{K}$ oraz weryfikuje prawo Curie–Weissa $\chi_\parallel(T) \propto (T - T_c)^{-1}$ ($< 0.5\%$) dla $T \in [80, 140]\,\mathrm{K}$.

- [ ] **Step 2: Run test to verify failure**
  Expected: FAIL (`study.llb` nie istnieje).

- [ ] **Step 3: Implement singularity-free Brillouin-Landau LLB RHS and FP64 Heun/RK23 integrators across all 4 lanes**
  - Zadbaj o to, aby w `H_eff` pola wymiany i demagnetyzacji były obliczane względem $\mathbf{M} = M_s^0 \mathbf{m}$ (zmienna długość $|\mathbf{m}|$ bezpośrednio wchodzi w potencjał Poissona / konwolucję Newella!).
  - Pamiętaj o przeliczeniu $A(T)/M_s^0$ z zachowaniem ciągłości energii w pełnej gęstości $E_{\mathrm{ex}} = \int A(T) (\nabla\mathbf{m}):(\nabla\mathbf{m})\,\mathrm{d}V$.

- [ ] **Step 4: Run parity & `compute-sanitizer` tests in Docker dev**
  Expected: PASS na 4 torach, `0 errors` w `compute-sanitizer --tool memcheck`.

- [ ] **Step 5: Commit**
  ```bash
  git add packages/fullmag-py/ crates/fullmag-ir/ crates/fullmag-plan/ crates/fullmag-engine/ backends/fdm/ backends/fem/ tests/physics/test_llb_curie_isotherm_and_curie_weiss.py
  git commit -m "feat(llb): add singularity-free Brillouin-Landau LLB solver across all 4 FP64 lanes"
  ```

---

### Task 6: Postprocesor dual-pass MFM po zakrzywionej powierzchni (`fullmag.analysis.mfm`) i pole zwrotne igły (`DipolarTipField`)

**Files:**
- Create: `packages/fullmag-py/src/fullmag/analysis/mfm.py`
- Modify: `packages/fullmag-py/src/fullmag/analysis/__init__.py`
- Modify: `packages/fullmag-py/src/fullmag/model/energy.py`, `crates/fullmag-ir/src/study.rs`, `crates/fullmag-plan/src/fem.rs`, `crates/fullmag-plan/src/fdm.rs` (`DipolarTipField`: analityczne pole monopolowo-dipolowe igły {eq}`eq-vdw-mfm-kernel-and-tip` działające jako zewnętrzny Zeeman na obu rodzinach solverów)
- Test: `packages/fullmag-py/tests/test_mfm_analysis_and_tip_field.py`

**Interfaces:**
- Consumes: Zarr / airbox `demag_phi` & `m`, równania {eq}`eq-vdw-mfm-phase-signal`–{eq}`eq-vdw-mfm-kernel-and-tip`.
- Produces: `compute_mfm_lift_scan(state, top_surface, lift_m=40e-9, tip_moment_z=..., tip_monopole_q=..., cantilever_q_over_k=..., pbc_periods=..., images=(3,3))` oraz `fm.DipolarTipField(position_m, moment_Am2, monopole_Am)`.

- [ ] **Step 1: Write failing test `test_mfm_terrain_following_analytical_derivatives_pbc`**
  Porównuje analityczne $\partial_z H_z$ i $\partial_z^2 H_z$ na zakrzywionej powierzchni $z_{\mathrm{top}}(x) + 40\,\mathrm{nm}$ z 1D/2D PBC przeciwko wyroczni z `scripts/test_strained_vdw_wrinkle_physics_analytics.py` oraz testuje brak kolizji z grzbietem o wysokości $55\,\mathrm{nm}$.

- [ ] **Step 2: Run test to verify failure**
  Expected: FAIL (`ImportError: cannot import name 'compute_mfm_lift_scan'`).

- [ ] **Step 3: Implement `mfm.py` and unified `DipolarTipField` energy term**

- [ ] **Step 4: Run tests to verify pass**
  Run: `pytest packages/fullmag-py/tests/test_mfm_analysis_and_tip_field.py -v` -> Expected: PASS.

- [ ] **Step 5: Commit**
  ```bash
  git add packages/fullmag-py/src/fullmag/analysis/ packages/fullmag-py/src/fullmag/model/energy.py crates/fullmag-ir/ crates/fullmag-plan/ packages/fullmag-py/tests/test_mfm_analysis_and_tip_field.py
  git commit -m "feat(mfm): add terrain-following periodic MFM analyzer and DipolarTipField back-action"
  ```

---

### Task 7: Integracja z OpenAPI v2 i interfejsem Control Room (`apps/control-room/`)

**Files:**
- Modify: schemat OpenAPI v2 oraz wygenerowane typy klienta w `apps/control-room/src/api/`
- Modify: `apps/control-room/src/modules/inspector/inspectors/objects/physics/ObjectPhysicsSpec.tsx` (pola `A_perp`, `Tc_field`, wybór trybu LLB / termodynamiki w inspektorze bez tworzenia równoległych szablonów)
- Modify: moduł `apps/control-room/src/modules/analysis/` (widok mapy dual-pass MFM lift-scan w istniejącym panelu analizy)
- Test: testy kontraktowe Vitest `apps/control-room/src/modules/inspector/**/*.test.tsx`

**Interfaces:**
- Consumes: zaktualizowany schemat `ProblemIR` oraz `fm.analysis.compute_mfm_lift_scan`.
- Produces: pełne round-trip Python $\leftrightarrow$ UI dla parametrów vdW/LLB i renderowanie przekroju MFM.

- [ ] **Step 1: Write failing Vitest component & OpenAPI schema tests**
- [ ] **Step 2: Run Vitest to verify failure**
  Run: `pnpm --dir apps/control-room test -- objectPhysicsInspector` -> Expected: FAIL.
- [ ] **Step 3: Regenerate OpenAPI types and wire Inspector + MFM Analysis panels using shared design tokens**
- [ ] **Step 4: Run Vitest, TypeScript check, and headless Chromium Playwright WebGL verification**
  Run: `pnpm --dir apps/control-room test && pnpm --dir apps/control-room typecheck` -> Expected: PASS + zweryfikowany render canvas bez błędów konsoli.
- [ ] **Step 5: Commit**
  ```bash
  git add apps/control-room/
  git commit -m "feat(ui): expose vdW exchange, LLB thermodynamics, and MFM lift scan in Control Room"
  ```

---

### Task 8: Wieloskalowy pakiet walidacyjny układu $\mathrm{Cr}_2\mathrm{Ge}_2\mathrm{Te}_6$ (*ACS Nano* 2023)

**Files:**
- Create: `tests/physics/strained_vdw_cgt_wrinkle/scenario_cgt_wrinkle_pbc.py`
- Create: `tests/physics/strained_vdw_cgt_wrinkle/test_cgt_temperature_sweep_and_mfm_fig2g.py`
- Create: `tests/physics/strained_vdw_cgt_wrinkle/test_cgt_rt_tip_switching_figs17.py`

**Interfaces:**
- Consumes: wszystkie komponenty z Task 1–7 (`WrinkleShell`, `A_perp`, spatial `Dind`, `Tc_field`, `LLBDynamics`, `compute_mfm_lift_scan`, `DipolarTipField`, 1D PBC).
- Produces: wykonywalna w `just docker-dev` wieloskalowa symulacja odtwarzająca główne zjawiska pracy O’Neill *et al.*

- [ ] **Step 1: Write end-to-end CGT scenarios (4 K stripe domains, 65–293 K localized wrinkle FM + Fig. 2g MFM contrast peak, and 293 K tip-induced reversal from Fig. S17)**
- [ ] **Step 2: Run initial validation in Docker dev container against analytical & qualitative physical gates**
  Oczekiwane asercje:
  - przy $T = 4\,\mathrm{K}$: płaskie skrzydła tworzą niezerowe domeny PMA;
  - przy $T = 75\text{–}115\,\mathrm{K}$ ($\varepsilon_{\mathrm{peak}} = 1.5\%$): $|m_{\mathrm{flank}}| < 0.02$, $|m_{\mathrm{crest}}| > 0.5$, oraz szczyt kontrastu fazowego $\Delta\phi_{\mathrm{pp}}(68\text{–}85\,\mathrm{K}) > \Delta\phi_{\mathrm{pp}}(4\,\mathrm{K})$;
  - przy $T = 293\,\mathrm{K}$ ($\varepsilon_{\mathrm{peak}} = 2.3\%$): zmarszczka utrzymuje remanentny sygnał i ulega odwróceniu po odwróceniu polaryzacji `DipolarTipField`.
- [ ] **Step 3: Tune numerical stopping tolerances / airbox grading if needed and re-verify on FEM GPU FP64 (`cuDSS`) + FEM CPU parity**
- [ ] **Step 4: Commit**
  ```bash
  git add tests/physics/strained_vdw_cgt_wrinkle/
  git commit -m "test(physics): add end-to-end CGT strained nanowrinkle PBC validation suite (ACS Nano 2023)"
  ```
