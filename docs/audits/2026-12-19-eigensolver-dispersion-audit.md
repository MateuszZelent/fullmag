# Audyt techniczny i fizyczny eigensolvera Fullmag: rozbieżności relacji dyspersji $f(\mathbf{k})$ dla wyższych częstotliwości i wyższych wektorów falowych

- **Data audytu:** `2026-12-19`
- **Badany stan repozytorium:** gałąź `master`, commit `af5ba41d92ad175eff8a240ff74c52f9fa7d2163`
- **Tryb pracy:** audyt tylko do odczytu (`read-only` względem źródeł solverów, runnera, API i UI)
- **Zakres:** wszystkie aktywne realizacje zagadnienia własnego i wyznaczania relacji dyspersji $f(\mathbf{k})$ w Fullmag — **FEM CPU**, **FEM GPU**, **FDM CPU**, **FDM GPU**, warstwa planera/runnera Rust, ekstrakcja `FourierProjection` / `BDMM` oraz wyrocznie analityczne w Control Room UI i bramkach walidacyjnych.

---

## 1. Streszczenie wykonawcze

Celem audytu było wyjaśnienie, dlaczego wyznaczane przez eigensolver relacje dyspersji fal spinowych $f(\mathbf{k})$ są zgodne z teorią w granicy długofalowej ($\mathbf{k} \to \mathbf{0}$, FMR / Kittel), natomiast **rozjeżdżają się z wzorami analitycznymi przy wyższych wektorach falowych $|\mathbf{k}|$ oraz wyższych częstotliwościach $f$**.

### Najważniejsze wnioski

1. **Bazowa algebra zlinearyzowanego równania LLG w granicy $\mathbf{k} \to \mathbf{0}$ jest poprawna na bieżącym `master`:**
   W produkcyjnym operatorze [poisson_airbox_shared_domain.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp#L5100-L5900) znaki, czynniki $\mu_0$ i $\gamma_0$, rzutowanie na płaszczyznę styczną $(\mathbf{e}_1, \mathbf{e}_2)$, sprzężenie wzajemne potencjału skalarnego $A_{q\phi} = -\mu_0 A_{\phi q}^H$, spójne statyczne pole odtwarzające wymiany (`R-2`) oraz słaba forma DMI ([dmi_weak_residual.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/dmi_weak_residual.cpp#L112-L215)) są wymiarowo i wariacyjnie spójne. Szereg błędów z wcześniejszego przeglądu z `2026-12-05` został już naprawiony na `master` (sekcja 3).
2. **Rozbieżności dla wysokich $\mathbf{k}$ i wysokich $f$ nie wynikają z jednego błędu znaku, lecz z pięciu grup defektów numeryczno-modelowych, specyficznych dla poszczególnych ścieżek obliczeniowych:**
   - **W ścieżce skończonych próbek FEM (`open_airbox_k0` + `FourierProjection`, CPU i GPU cuDSS):**
     1. **Niesymetryczne skupienie masy (`LUMPED_NODAL_LLG`) względem spójnego demagu P1/P2 (F1 — Krytyczny):** wymuszane bezwarunkowo w [eigen_shared_domain.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_shared_domain.rs#L1697-L1700) tłumi dynamiczną energię magnetostatyczną czynnikiem $\operatorname{sinc}^4(kh/2) \approx 1 - \frac{1}{3}(kh)^2$, co **kradnie efektywną sztywność wymiany** $A_{\text{ex},zz}^{\text{eff}} = A_{\text{ex}}\bigl[1 - c\,(h_{xy}/l_{\text{ex}})^2\bigr]$. Dla flagowego benchmarku CoFeB $1.7\text{ nm}$ ($h = 14\text{ nm}$) zaniża to częstotliwość o **$-7.7\%$ przy $20\text{ rad}/\mu\text{m}$**, **$-17.1\%$ przy $40\text{ rad}/\mu\text{m}$** i **$-22.8\%$ przy $60\text{ rad}/\mu\text{m}$**.
     2. **Obcięcie wysokich częstotliwości przez budżet modów `plan.count` (F3 — Krytyczny):** potwierdzone bezpośrednio w dowodzie [capability-matrix-v0.md](file:///home/kkingstoun/git/fullmag/fullmag/docs/specs/capability-matrix-v0.md#L1197) (`count = 160` zwraca tylko najniższe mody do $2.2189\text{ GHz}$ z $267$ modów obecnych w oknie $[0.25, 3.25]\text{ GHz}$, przez co dla $|k_x| > 31\text{ rad}/\mu\text{m}$ widmo $I(k, f)$ pokazuje wyłącznie listki boczne niższych modów).
     3. **Pominięcie więzów skończonego falowodu ($B_{\text{demag}}$, $k_{\perp,m}$) i podpasm szerokościowych na karcie `FourierDispersionSpectrumCard` (F11 — Wysoki)** oraz kwadratura punktowa $V_e/4$ w `FourierProjection` (F10 — Wysoki).
   - **W ścieżce periodycznej 3D FEM Floquet ($\mathbf{k} \neq \mathbf{0}$) i FEM BDMM:**
     1. **Szew fazowy `full_field_phase_constrained` zamiast przesuniętej pochodnej obwiedni Blocha `shifted_envelope` $(\nabla - i\mathbf{k})$ (F2 — Krytyczny):** elementy P1 interpolują szybkozmienną falę nośną $e^{-i\mathbf{k}\cdot\mathbf{r}}$ zwykłym gradientem $\nabla N_a$. Ze spójną macierzą masy P1 daje to systematyczne **zawyżenie (blue-shift)** częstości wymiany o $+\frac{(kh)^2}{12}$ (do $+20\text{--}50\%$ przy $kh \to \pi$), **załamanie liniowej dyspersji DMI** ($\propto \sin(kh)/h \to 0$), a powyżej granicy pierwszej strefy Brillouina $|\mathbf{k}\cdot\mathbf{L}| > \pi$ **składa mod podstawowy z powrotem do niskich częstotliwości** przy jednoczesnym nałożeniu niezłożonego warunku brzegowego `dtn_robin` $\beta = |\mathbf{k}_\parallel|$.
     2. **Brak $k$-zależnego warunku zewnętrznego airboxa dla falowodów 1D-periodycznych (`periodic_axis_count == 1`) (F5 — Wysoki)** oraz niedostateczna rozdzielczość pionowa dla zaniku $e^{-|\mathbf{k}_\parallel||z|}$ (F6 — Wysoki).
   - **We wszystkich trzech ścieżkach spektralnych FDM (`bloch_slab_eigen`, `fdm/bdmm`, 1D-z Virieux `floquet_dispersion_1d` CPU/GPU):**
     1. **Hybrydowa niespójność operatorów (F4 — Krytyczny):** demagnetyzacja używa **ciągłego** $|\mathbf{k}|$, podczas gdy wymiana używa dyskretnego symbolu różnicowego $\frac{4}{\Delta^2}\sin^2(k\Delta/2)$ ($-18.9\%$ przy $k\Delta = \pi/2$, $-59.5\%$ i $v_g \to 0$ przy $k\Delta = \pi$), a DMI symbolu $\frac{\sin(k\Delta)}{\Delta}$ (całkowity zanik nieodwzajemności przy $k\Delta = \pi$). W kolumnach $1 \times 1 \times N_z$ brak walidacji $|k_x| \le \pi/\Delta x$ pozwala zadawać duże $L_x = \Delta x$, powodując niefizyczne zawijanie wymiany i akustyki powyżej $\pi/\Delta x$ przy rosnącym demagu.
     2. **Schodkowa dyskretyzacja DG0 po grubości ($N_{xz}^{(i,i)} = 0$) i wariacyjne przesztywnienie bazy `BlochBasis(M, P)` (F7 — Wysoki).**
   - **W solverach algebraicznych dla wysokich okien częstotliwościowych $f$ (CPU SLEPc vs GPU cuDSS):**
     1. **CPU Floquet SLEPc (F8 — Wysoki):** rzadkie rozmieszczenie shiftów dla wysokich okien (`max_width_ratio = 0.35`, limit 16 podokien), wyłączona bezwładność Sylvestera dla `q_complex_dof_count <= 256` oraz $\alpha > 0$, zamrożone `ncv` przy podwajaniu `nev` w pętli `refill` i ciche uznawanie niekompletnego okna (`"partial"`) za `"ok"` w polityce `best_effort`.
     2. **GPU cuDSS Augmented Ritz (F9 — Wysoki):** agresywna deflacja kierunków Kryłowa (`1e-4`) i Grama (`1e-8`) przy klastrach wysokich modów, liniowo rosnąca martwa strefa `guard_hz` na krawędziach podokien oraz brak przesunięcia częstotliwości $\mathcal{O}(\alpha^2)$ (tłumienie wyłącznie perturbacyjne 1. rzędu).
   - **W warstwie modeli analitycznych i walidacji (F11–F14):**
     Domyślne wyrocznie (`kalinikos_slab_n0` w Rust/Python oraz `ks_diagonal` nadpisywany przy każdym auto-syncu sesji w UI) pomijają **macierz hybrydyzacji między modami grubościowymi DE–PSSW (`ks_matrix`, wyrazy $P_{nn'}, Q_{nn'}$)**, która dla $kt \gtrsim 0.5\text{--}2$ otwiera przerwy antykrzyżowań rzędu gigaherców. Żadna automatyczna bramka CI nie weryfikuje wielowarstwowego 3D demagu przy wysokim $kt$ przeciwko pełnej wielomodowej teorii Kalinikosa–Slavina.

---

## 2. Architektura eigensolvera i ścieżek dyspersji w Fullmag

Zgodnie z kontraktem czterech realizacji ([backend-golden-masterplan.md](file:///home/kkingstoun/git/fullmag/fullmag/docs/architecture/backend-golden-masterplan.md#L1-L120)), wyznaczanie relacji dyspersji $f(\mathbf{k})$ przebiega w Fullmag przez rozłączne tory wykonawcze zestawione poniżej.

```mermaid
flowchart TD
    DSL["Python DSL / ProblemIR (Eigenmodes, DispersionKPath, BlochDynamicMatrix)"]
    PLAN["fullmag-plan (fem.rs, fem_bdmm.rs, bdmm.rs)"]
    DSL --> PLAN

    PLAN -->|"FEM k != 0 lub FEM BDMM"| FEM_FL["FEM Shared-Domain Floquet (full_field_phase_constrained)"]
    PLAN -->|"FEM k = 0 + FourierProjection"| FEM_K0["FEM Shared-Domain open_airbox_k0 (LUMPED_NODAL_LLG)"]
    PLAN -->|"FDM 1x1xNz Bloch Slab"| FDM_BS["FDM Bloch Slab (bloch_slab.rs, gęsty LAPACK/faer)"]
    PLAN -->|"FDM Patterned BDMM"| FDM_BDMM["FDM BDMM (fdm/bdmm, baza Fouriera x DCT-II)"]
    PLAN -->|"FDM 1D-z Magnetoelastic"| FDM_ME["FDM 1D-z Virieux Floquet (floquet_dispersion_1d CPU / CUDA)"]

    FEM_FL -->|"CPU: SLEPc/MUMPS"| CPU_FL["floquet_modal_solver.cpp / production_cpu_modal_eigen.cpp"]
    FEM_FL -->|"GPU: SLEPc/BoomerAMG (count <= 64)"| GPU_SLEPC["modal_petsc_slepc.cpp"]
    FEM_K0 -->|"CPU: SLEPc/MUMPS"| CPU_K0["production_cpu_modal_eigen.cpp"]
    FEM_K0 -->|"GPU: cuDSS + Sylvester + Ritz"| GPU_CUDSS["modal_cudss_shift.cpp / modal_augmented_window.cpp"]

    CPU_K0 --> FP["eigen_output.rs (FourierProjection: węzłowa suma faz)"]
    GPU_CUDSS --> FP
    CPU_FL --> UI["Control Room UI (BlochDispersionBandCard / FourierDispersionSpectrumCard / EigenmodeSpectrumCard)"]
    GPU_SLEPC --> UI
    FP --> UI
    FDM_BS --> UI
    FDM_BDMM --> UI
    FDM_ME --> UI
```

| Ścieżka dyspersji | Realizacja CPU / GPU | Reprezentacja przestrzenna $\mathbf{k}$ | Magnetostatyka dynamiczna | Główny mechanizm błędu przy wysokim $\mathbf{k}$ / wysokim $f$ |
| :--- | :--- | :--- | :--- | :--- |
| **FEM `open_airbox_k0` + `FourierProjection`** | **FEM CPU** (SLEPc/MUMPS) oraz **FEM GPU** (`cuDSS` + Sylvester + Augmented Ritz) | Skończona siatka 3D P1 ($\delta\mathbf{m}$), post-hoc projekcja Fouriera | Skalarny potencjał P2 (lub P1 fallback) w airboxie | **F1:** tłumienie demagu $\operatorname{sinc}^4(kh/2)$ przez `LUMPED_NODAL_LLG`; **F3:** obcięcie `plan.count`; **F10/F11:** kwadratura $V_e/4$ i brak podpasm falowodu w UI |
| **FEM Periodic Floquet ($\mathbf{k} \neq \mathbf{0}$) i FEM BDMM** | **FEM CPU** (zespolony SLEPc/MUMPS); **FEM GPU** (fallback SLEPc `count <= 64`; `cuDSS` niedostępny dla zespolonego $k \neq 0$) | Zespolone warunki szwu $C(\mathbf{k})$ (`full_field_phase_constrained`), wnętrze zwykłe P1 | Zredukowany blok Poissona z warunkiem szwu + `dtn_robin` (tylko dla 2D PBC) | **F2:** blue-shift spójnej masy P1, zanik DMI $\sin(kh)/h$, składanie strefy dla $|\mathbf{k}\cdot\mathbf{L}| > \pi$ + konflikt z `dtn_robin`; **F5:** statyczne BC dla 1D PBC; **F8:** gubienie modów wysokiego $f$ (`best_effort`) |
| **FDM Bloch Slab (`1x1xNz`)** | **FDM CPU** ([bloch_slab.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-fdm-demag/src/bloch_slab.rs#L375-L420), gęste QR $2N_z \times 2N_z$) | Analityczna fala płaska w $(x,y)$, warstwy DG0 w $z$ | Ciągłe analityczne jądro płytowe 1D-z $G_{ij}(|\mathbf{k}|)$ | **F4:** dyskretny symbol wymiany $\sin^2(k\Delta/2)$ vs ciągły demag $|\mathbf{k}|$, brak strażnika $|k| \le \pi/\Delta$; **F7:** brak wewnątrzwarstwowego $N_{xz}^{(i,i)}$ (DG0) |
| **FDM BDMM (`BlochDynamicMatrix`)** | **FDM CPU** ([spectrum.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fdm/bdmm/spectrum.rs#L49-L75), rzutowany ołówek $\le 512$) | Siatka różnicowa w $(x,y,z)$ rzutowana na `BlochBasis(M, P)` | FFT konwolucja z przesuniętym ciągłym jądrem Blocha | **F4:** dyskretna wymiana i DMI ($\sin(k\Delta)/\Delta \to 0$) vs ciągły demag; **F7:** przesztywnienie wariacyjne uciętą bazą $P$ cosinusów DCT-II |
| **FDM 1D-z Magnetoelastic / Piezo Floquet** | **FDM CPU** ([floquet_dispersion_1d.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fdm/cpu/elastodynamics/floquet_dispersion_1d.cpp#L650-L720)) i **FDM GPU** (`floquet_dispersion_1d.cu`) | Siatka naprzemienna Virieux w $z$, symbol różnicowy w $x$ | Ciągły 1D-z operator płytowy w $|k_x|$ | **F4:** symbol Virieux $d_x = \frac{2i}{\Delta x}\sin(k_x\Delta x/2)$ i $\mu_x = \cos(k_x\Delta x/2) \to 0$ vs ciągły demag $|k_x|$; brak DMI i pól $K_u(z)$ |
| **FEM 2.5D Waveguide Cross-Section** *(niepodpięty)* | Tylko biblioteka C++ ([floquet_waveguide_cross_section.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/floquet_waveguide_cross_section.cpp#L140-L240)) | Przesunięty operator $D_k = \nabla_\perp - i k \hat{\mathbf{z}}$ na przekroju 2D | Przekrojowy Poisson 2D z członem $k^2 \phi$ | Ograniczony do gęstego solvera $N \le 4096$ (`kMaxDenseCrossSectionDofs`) i **niepodpięty** do produkcyjnego 3D `eigsolve` |
| **FEM Legacy Non-Shared Fallback** | Rust CPU ([eigen_operator.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_operator.rs#L680-L895)) | Szew fazowy bez airboxa | **Brak dynamicznego demagu** | **F13:** brak dynamicznego demagu, niefizyczny izotropowy czynnik DMI `(k_x + k_y)` |

---

## 3. Weryfikacja bazowego ołówka zlinearyzowanego LLG ($\mathbf{k} \to \mathbf{0}$) i status napraw po `2026-12-05`

Przed analizą błędów wysokiego $\mathbf{k}$ zweryfikowano równania ołówka energetyczno-żyrotropowego w [poisson_airbox_shared_domain.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp#L5100-L5900) względem dokumentacji [0830-fem-poisson-airbox-modal-eigen.md](file:///home/kkingstoun/git/fullmag/fullmag/docs/physics/0830-fem-poisson-airbox-modal-eigen.md):

$$\begin{bmatrix} A_{qq} & A_{q\phi} \\ A_{\phi q} & A_{\phi\phi} \end{bmatrix} \begin{bmatrix} q \\ \phi \end{bmatrix} = \lambda \begin{bmatrix} B_{qq}(\alpha) & 0 \\ 0 & 0 \end{bmatrix} \begin{bmatrix} q \\ \phi \end{bmatrix}, \qquad \lambda = i\omega \text{ (forma zespolona)} \quad \text{lub} \quad A_{\text{red}} q = \omega (i G) q.$$

### 3.1. Potwierdzone elementy poprawne w granicy $\mathbf{k} \to \mathbf{0}$

- **Baza styczna i orientacja żyrotropowa:** lokalna baza ortonormalna $(\mathbf{e}_1, \mathbf{e}_2, \mathbf{m}_0)$ spełnia $\mathbf{e}_1 \times \mathbf{e}_2 = \mathbf{m}_0$, a blok żyrotropowy $B_{qq}$ ma poprawny czynnik skalarny $\frac{\mu_0 M_s}{\gamma_0}$ ([poisson_airbox_shared_domain.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp#L5337-L5367)), co prowadzi do dokładnego równania częstości $\omega = \gamma_0 \sqrt{H_{11} H_{22} - H_{12}^2}$ w jednostkach SI.
- **Sprzężenie magnetostatyczne i eliminacja Schura:** blok więzów Gaussa $A_{\phi q} q + A_{\phi\phi} \phi = 0$ realizuje słabą formę $\nabla\cdot(\nabla\phi - M_s \delta\mathbf{m}) = 0$, a sprzężenie zwrotne $A_{q\phi} = -\mu_0 A_{\phi q}^H$ daje dodatnio określony wkład energii magnetostatycznej $q^H (\mu_0 A_{\phi q}^H A_{\phi\phi}^{-1} A_{\phi q}) q \ge 0$.
- **Znak i czynnik $2$ w DMI:** słaba forma w [dmi_weak_residual.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/dmi_weak_residual.cpp#L112-L215) (wspólna dla statyki i dynamiki) odtwarza dla małych $kh \ll 1$ dokładne przesunięcie nieodwzajemne Moon et al. (PRB 88, 184404, 2013):
  $$\Delta\omega_{\text{DMI}}(\mathbf{k}) = \frac{2\gamma_0 D_{\text{int}}}{\mu_0 M_s} (\mathbf{m}_0 \times \hat{\mathbf{n}}_{\text{int}})\cdot\mathbf{k}.$$
- **Elementy naprawione na `master` od czasu przeglądu z `2026-12-05`:**
  1. Wzajemność zespolonego bloku $A_{q\phi} = -\mu_0 A_{\phi q}^H$ dla Floqueta ([poisson_airbox_shared_domain.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp#L8190-L8193)).
  2. Czas życia buforów `ComplexSparseMatrix` w `floquet_airbox_operator` ([floquet_airbox_operator.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/floquet_airbox_operator.cpp#L1026-L1036)).
  3. Poprawka obramowanego kroku Newtona w `refine_production_split_ritz_pair` ([poisson_airbox_schur_matshell.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/operators/poisson_airbox_schur_matshell.cpp#L3171-L3482)).
  4. Obsługa elementów kwadratowych $P_2$ dla potencjału skalarnego $\phi$ (`MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P2`) oraz zewnętrzny warunek `dtn_robin` ($\beta = |\mathbf{k}_\parallel|$) dla geometrii dwuosiowo periodycznych (`periodic_axis_count == 2`).

---

## 4. Szczegółowa analiza przyczyn rozbieżności przy wysokich $\mathbf{k}$ i wysokich $f$

Poniżej zestawiono wszystkie zidentyfikowane mechanizmy powodujące rozjazd relacji dyspersji $f(\mathbf{k})$ z analityką w reżimie wyższych wektorów falowych i wyższych częstotliwości, uporządkowane według kategorii i wagi wpływu.

---

### Kategoria A — Dyskretyzacja przestrzenna FEM i reprezentacja Blocha dla wysokich $\mathbf{k}$

#### F1 [KRYTYCZNY] — Niesymetryczne skupienie masy (`LUMPED_NODAL_LLG`) względem spójnego demagu Galerkina P1/P2 w `open_airbox_k0`: tłumienie magnetostatyki $\operatorname{sinc}^4(kh/2)$ i kradzież efektywnej wymiany

- **Lokalizacja w kodzie:**
  - [eigen_shared_domain.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_shared_domain.rs#L1697-L1700) — bezwarunkowe ustawienie `MODAL_INTERACTIONS_FLAG_LUMPED_NODAL_LLG` dla każdego rozwiązania `open_airbox_k0` (analogicznie `MODAL_MTJ_FLAG_LUMPED_MASS` w [fem.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-plan/src/fem.rs#L9029-L9031)).
  - [poisson_airbox_shared_domain.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp#L4375-L4380), [linie 5246–5367](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp#L5246-L5367), [linie 6653–6670](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp#L6653-L6670), [linie 6773–6836](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp#L6773-L6836).
- **Mechanizm fizyczno-matematyczny:**
  Gdy aktywna jest flaga `LUMPED_NODAL_LLG`, macierz żyrotropowa $B_{qq}$, statyczne pole odtwarzające $\mu_0 M_s H_{\text{eq}}$ oraz lokalna anizotropia jednoosiowa/sześcienna ($-H_k$) są **skupione w węzłach** (ich dyskretny symbol Fouriera wynosi dokładnie $1$, niezależnie od $kh$). Jednocześnie:
  1. Sztywność wymiany $A_{qq}^{\text{ex}}$ używa spójnej macierzy sztywności P1 o symbolu $\tilde{k}_{\text{P1}}^2 = \frac{4}{h^2}\sin^2(kh/2) = k^2\bigl(1 - \frac{(kh)^2}{12} + \dots\bigr)$.
  2. Sprzężenie magnetostatyczne $A_{\phi q}$ całkuje ciągłe funkcje kształtu P1 $\delta\mathbf{m}_h(\mathbf{r}) = \sum_a \mathbf{q}_a N_a(\mathbf{r})$ przeciwko $\nabla\phi_h$ ($P_2$ lub $P_1$). Ponieważ transformata Fouriera funkcji kapeluszowej P1 wynosi $\widehat{N}(k) = h\,\operatorname{sinc}^2(kh/2)$ (gdzie $\operatorname{sinc}(u) = \frac{\sin u}{u}$), dynamiczne pole odmagnesowujące rzutowane z powrotem na funkcje P1 i podzielone przez **skupioną** (niezależną od $k$) masę $B_{qq}^{\text{lumped}}$ ulega tłumieniu czynnikiem **czwartej potęgi sinc**:

  $$N_{\text{demag}}^{\text{num}}(k) \approx N_{\text{demag}}^{\text{exact}}(k)\,\operatorname{sinc}^4\!\left(\frac{k h_{xy}}{2}\right) = N_{\text{demag}}^{\text{exact}}(k)\left(1 - \frac{(k h_{xy})^2}{3} + \mathcal{O}\bigl((kh_{xy})^4\bigr)\right).$$

  Dla cienkiej warstwy nasyconej w płaszczyźnie ($N_{zz}^{\text{exact}}(k) = P_{\text{eff}}(kt) = \frac{1 - e^{-kt}}{kt} \approx 1 - \frac{1}{2}kt$) rozwinięcie składowej prostopadłej sztywności $H_{zz}^{\text{num}}(k)$ daje:

  $$H_{zz}^{\text{num}}(k) \approx H_{\text{ext}} + M_s\,\operatorname{sinc}^4\!\left(\frac{kh_{xy}}{2}\right)\left(1 - \frac{1}{2}|k|t\right) - H_k + M_s l_{\text{ex}}^2 k^2\left(1 - \frac{(kh_{xy})^2}{12}\right)$$

  $$= H_{\text{ext}} + (M_s - H_k) - \frac{1}{2} M_s t |k| + M_s \Bigl[l_{\text{ex}}^2 - c\,h_{xy}^2\Bigr] k^2 + \mathcal{O}(k^3),$$

  gdzie $l_{\text{ex}} = \sqrt{2A_{\text{ex}}/(\mu_0 M_s^2)}$, a stała geometryczna siatki wynosi $c = \frac{1}{3}$ w 1D (oraz $c \approx \frac{1}{4}\text{--}\frac{1}{3}$ na siatkach czworościennych 3D).
  - **Kluczowy skutek:** błąd rzędu $-\frac{1}{3} M_s h_{xy}^2 k^2$ skaluje się identycznie z $k^2$ jak wymiana! Efektywna sztywność wymiany w kierunku prostopadłym zostaje trwale pomniejszona do:
    $$A_{\text{ex},zz}^{\text{eff}} = A_{\text{ex}}\left[1 - c\left(\frac{h_{xy}}{l_{\text{ex}}}\right)^2\right].$$
    Gdy rozmiar elementu $h_{xy}$ jest porównywalny z długością wymienną $l_{\text{ex}}$ (standard w mikromagnetyzmie cienkich warstw!), błąd przy wysokim $k$ jest błędem rzędu $\mathcal{O}(1)$, a w materiałach z silną anizotropią PMA ($M_s - H_k \ll M_s$) dominuje nad całym członem sztywności już przy umiarkowanych wektorach falowych!
- **Weryfikacja ilościowa (obliczona dla flagowego benchmarku CoFeB z repozytorium):**
  Dla parametrów z [cofeb_2300x700_p2_dense_dispersion.py](file:///home/kkingstoun/git/fullmag/fullmag/examples/cofeb_2300x700_p2_dense_dispersion/cofeb_2300x700_p2_dense_dispersion.py#L28-L75) ($t = 1.7\text{ nm}$, $M_s = 521\text{ kA/m}$, $A_{\text{ex}} = 15\text{ pJ/m}$, $K_{u1} = 164.814\text{ kJ/m}^3$, $B_0 = 25\text{ mT}$, siatka $h_{xy} = 14\text{ nm}$, $l_{\text{ex}} = 9.38\text{ nm}$, $(h_{xy}/l_{\text{ex}})^2 = 2.23$, geometria Damon–Eshbach):

  | $\|k\|\;[\text{rad}/\mu\text{m}]$ | $k h_{xy}\;[\text{rad}]$ | Analityka KS $f_{\text{KS}}(k)\;[\text{GHz}]$ | Model dyskretny `LUMPED_NODAL_LLG` + P1/P2 demag $[\text{GHz}]$ | Błąd względny $\Delta f / f_{\text{KS}}$ |
  | :---: | :---: | :---: | :---: | :---: |
  | `0` | `0.00` | `0.9601` | `0.9601` | **`0.00%`** |
  | `10` | `0.14` | `1.1596` | `1.1328` | **`-2.31%`** |
  | `20` | `0.28` | `1.6534` | `1.5258` | **`-7.72%`** |
  | `30` | `0.42` | `2.4550` | `2.1346` | **`-13.05%`** |
  | `40` | `0.56` | `3.5757` | `2.9631` | **`-17.13%`** |
  | `60` | `0.84` | `6.7871` | `5.2418` | **`-22.77%`** |

  Nawet dla klasycznego Permalloya bez PMA ($t = 10\text{ nm}$, $M_s = 800\text{ kA/m}$, $A_{\text{ex}} = 13\text{ pJ/m}$, $B_0 = 100\text{ mT}$, $h_{xy} = 10\text{ nm}$, $l_{\text{ex}} = 5.69\text{ nm}$) ten sam mechanizm zaniża częstość o **`-3.07%` przy $50\text{ rad}/\mu\text{m}$**, **`-7.50%` przy $80\text{ rad}/\mu\text{m}$** i **`-15.09%` przy $120\text{ rad}/\mu\text{m}$**.

---

#### F2 [KRYTYCZNY] — Reprezentacja szwowa `full_field_phase_constrained` P1 zamiast przesuniętej obwiedni Blocha `shifted_envelope` $(\nabla - i\mathbf{k})$ w 3D FEM Floquet i FEM BDMM

- **Lokalizacja w kodzie:**
  - [floquet_bloch_scalar.hpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/floquet_bloch_scalar.hpp#L26-L29) i [floquet_bloch_scalar.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/floquet_bloch_scalar.cpp#L48-L73) — mimo że dla skalarnego potencjału zaimplementowano wariant `shifted_envelope`, produkcyjny operator magnetyczno-powietrzny sztywno wymusza `full_field_phase_constrained` w [floquet_airbox_operator.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/floquet_airbox_operator.cpp#L849-L850) ([oraz linie 1003–1004](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/floquet_airbox_operator.cpp#L1003-L1004)) i [poisson_airbox_shared_domain.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp#L8100-L8103).
  - Przekrojowy asembler 2.5D [floquet_waveguide_cross_section.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/floquet_waveguide_cross_section.cpp#L150-L230) używa dokładnej przesuniętej pochodnej $D_k = \nabla_\perp - i k \hat{\mathbf{z}}$, ale jest ograniczony do gęstego solvera $N \le 4096$ i **nie jest podpięty** do produkcyjnego 3D `eigsolve`.
  - [eigen_bdmm.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_bdmm.rs#L40-L47) — ograniczony rozkład harmonicznych w FEM BDMM.
- **Mechanizm fizyczno-matematyczny (trzy niezależne błędy dla wysokiego $\mathbf{k}$):**
  W sformułowaniu `full_field_phase_constrained` funkcje bazowe P1 interpolują pełne, szybko oscylujące pole fazorowe $\widetilde{\mathbf{m}}(\mathbf{r}) = \mathbf{u}_{\mathbf{k}}(\mathbf{r}) e^{-i\mathbf{k}\cdot\mathbf{r}}$ za pomocą zwykłych gradientów $\nabla N_a$, a wektor falowy $\mathbf{k}$ wchodzi **wyłącznie** przez zespoloną macierz sklejania par węzłów na ścianach periodycznych $A_{\text{red}}(\mathbf{k}) = C(\mathbf{k})^H A C(\mathbf{k})$ z czynnikiem $e^{-i\mathbf{k}\cdot\mathbf{L}}$.
  1. **Systematyczne zawyżenie (blue-shift) częstości wymiany przez spójną masę P1:**
     W odróżnieniu od `open_airbox_k0`, ścieżka periodyczna Floqueta nie ustawia `LUMPED_NODAL_LLG` i korzysta ze **spójnej** macierzy masy P1 $B_{qq}^{\text{cons}}(k) \propto 1 - \frac{2}{3}\sin^2(kh/2)$. Iloraz Rayleigha sztywności P1 przez spójną masę P1 daje:
     $$\omega_{\text{ex}}^{\text{P1-cons}}(k) = D_{\text{ex}} \frac{\frac{4}{h^2}\sin^2(kh/2)}{1 - \frac{2}{3}\sin^2(kh/2)} = D_{\text{ex}} k^2 \left(1 + \frac{(kh)^2}{12} + \frac{(kh)^4}{240} + \dots\right).$$
     Zamiast dokładnego $k^2$ (które w jednorodnej warstwie dałoby sformułowanie obwiedniowe `shifted_envelope` $(\nabla - i\mathbf{k})\mathbf{u}_{\mathbf{k}}$ już dla **jednego** elementu w płaszczyźnie!), częstość rośnie **szybciej niż analityczne $k^2$**: błąd wynosi `$+5.3%$` przy $kh = 1.2$, `$+12.4%$` przy $kh = 1.6$ i aż `$+21.6%$` w 1D (a na siatkach czworościennych 3D do `$+40\text{--}60%$`) w pobliżu granicy Nyquista siatki $kh \to \pi$. W szczególności dla małych komórek elementarnych z 1–2 elementami na okres $L$ (np. [fem_eigenmodes_dispersion_k_path.py](file:///home/kkingstoun/git/fullmag/fullmag/examples/fem_eigenmodes_dispersion_k_path.py#L29-L35), gdzie $L = 40\text{ nm}$, `nx = 1`) interpolacja liniowa między dwoma zszytymi ścianami kompletnie traci zdolność reprezentacji fali wewnątrz komórki, gdy $|\mathbf{k}\cdot\mathbf{L}| \gtrsim 1$.
  2. **Załamanie nieodwzajemnej dyspersji DMI przy wysokim $k$:**
     Operator pierwszej pochodnej DMI ([poisson_airbox_shared_domain.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp#L5619-L5728)) ma na siatce P1 symbol proporcjonalny do $\frac{\sin(kh)}{h}$. Dla $kh \gtrsim 1.5$ funkcja $\sin(kh)$ przestaje rosnąć i dąży do **zera** przy $kh \to \pi$, powodując niefizyczne zagięcie w dół i zanik asymetrii $\Delta f_{\text{DMI}}(k) = f(+k) - f(-k)$ zamiast liniowego wzrostu z $k$. *(Uwaga poboczna: spójne statyczne pole odtwarzające `R-2` w [poisson_airbox_shared_domain.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp#L4732-L4809) obejmuje tylko wymianę, pomijając statyczne DMI na krawędziach z nachyleniem Roharta–Thiaville'a).*
  3. **Składanie strefy Brillouina dla $|\mathbf{k}\cdot\mathbf{L}| > \pi$ oraz wewnętrzna sprzeczność z warunkiem `dtn_robin`:**
     Macierz szwu $C(\mathbf{k})$ zależy wyłącznie od $(\mathbf{k}\cdot\mathbf{L}) \bmod 2\pi$. Jeżeli użytkownik zada ścieżkę `DispersionKPath` wychodzącą poza pierwszą strefę Brillouina wybranej superkomórki $|\mathbf{k}\cdot\mathbf{L}| > \pi$, najniższa wartość własna odpowiada zredukowanemu wektorowi $\mathbf{q} = \mathbf{k} - \mathbf{G} \in [-\pi/L, \pi/L]$, podczas gdy fizyczna fala o wektorze $\mathbf{k}$ przeskakuje do wyższego pasma! Co gorsza:
     - Na górnej i dolnej granicy airboxa warunek `dtn_robin` ([eigen_shared_domain_geometry.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_shared_domain_geometry.rs#L303-L310), [floquet_airbox_operator.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/floquet_airbox_operator.cpp#L702-L719)) nakłada **niezredukowany** współczynnik zaniku $\beta = |\mathbf{k}_\parallel|$, mimo że szwy boczne wymuszają fazę **zredukowaną** $\mathbf{q} \neq \mathbf{k}_\parallel$ — tworząc niespójne matematycznie zagadnienie brzegowe poza 1. strefą Brillouina.
     - W ścieżce `FEM BDMM` funkcja rozkładająca harmoniczne [eigen_bdmm.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_bdmm.rs#L40-L47) generuje wyłącznie rzędy `0` oraz pojedyncze osie `sign in [-1, 1]`, pomijając wszystkie wyższe strefy $|\mathbf{n}| \ge 2$ oraz strefy przekątniowe 2D $(\pm 1, \pm 1)$.

---

#### F3 [KRYTYCZNY] — Ucięcie widma wysokich częstotliwości i wysokich $\mathbf{k}$ przez budżet `plan.count` w `open_airbox_k0` + `FourierProjection`

- **Lokalizacja w kodzie i dowodach:**
  - [eigen_output.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_output.rs#L5140-L5326) oraz [linie 5940–5945](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_output.rs#L5940-L5945).
  - [cofeb_finite_dispersion_gpu.py](file:///home/kkingstoun/git/fullmag/fullmag/examples/cofeb_finite_dispersion_gpu.py#L68-L90) (`count = 64`, `frequency_max = 3.2e9`, siatka $k_x \in [-40, 40]\text{ rad}/\mu\text{m}$).
  - [cofeb_2300x700_p2_dense_dispersion.py](file:///home/kkingstoun/git/fullmag/fullmag/examples/cofeb_2300x700_p2_dense_dispersion/cofeb_2300x700_p2_dense_dispersion.py#L69-L94) (`count = 160`, `frequency_max = 3.25e9`, siatka $k_x \in [-40, 40]\text{ rad}/\mu\text{m}$).
  - Udokumentowany receipt wykonania GPU w [capability-matrix-v0.md](file:///home/kkingstoun/git/fullmag/fullmag/docs/specs/capability-matrix-v0.md#L1197).
- **Mechanizm i dowód liczbowy:**
  W dwuwymiarowej próbce o wymiarach $L_x \times L_y$ liczba stojących modów fal spinowych $(n_x, n_y)$ o wektorze falowym $|\mathbf{k}| \le K$ rośnie kwadratowo zgodnie z prawem Weyla $N_{\text{2D}}(K) \approx \frac{L_x L_y}{4\pi} K^2$ (powiększona o mody krawędziowe). Jeżeli w oknie $[f_{\min}, f_{\max}]$ znajduje się więcej modów niż zadane `count`, solver zwraca wyłącznie `count` **najniższych częstotliwościowo** modów.
  - W oficjalnym receipcie GPU ([capability-matrix-v0.md](file:///home/kkingstoun/git/fullmag/fullmag/docs/specs/capability-matrix-v0.md#L1197)) bezwładność Sylvestera wykazała w oknie $[0.25, 3.25]\text{ GHz}$ dokładnie **$267$ modów własnych**, lecz parametr `count = 160` obciął wynik do przedziału **$[0.5758, 2.2189]\text{ GHz}$**!
  - Powyżej $|k_x| \approx 31\text{ rad}/\mu\text{m}$ (gdzie fizyczna częstotliwość przekracza $2.22\text{ GHz}$, sięgając analitycznie $3.58\text{ GHz}$ przy $40\text{ rad}/\mu\text{m}$) w wyeksportowanym pliku `fourier_spectrum.v2.json` **nie istnieje ani jeden obliczony mod rezonansowy**. Mapa ciepła $I(k_x, f)$ oraz automatyczny wybór piku `peak_k` wyświetlają dla $|k_x| \in [31, 40]\text{ rad}/\mu\text{m}$ wyłącznie ogony dyfrakcyjne $\operatorname{sinc}^2\bigl((k_x - k_m)L_x/2\bigr)$ modów o częstości $\le 2.22\text{ GHz}$, tworząc pozorne poziome wypłaszczenie / urwanie gałęzi dyspersji. Analogicznie w `cofeb_finite_dispersion_gpu.py` (`count = 64`) widmo urywa się już przy $|k_x| \approx 25\text{ rad}/\mu\text{m}$.

---

### Kategoria B — Błędy operatorów spektralnych FDM dla wysokich $\mathbf{k}$ i wysokich $f$

#### F4 [KRYTYCZNY] — Hybrydowa niespójność operatorów w trzech ścieżkach FDM (dyskretny symbol różnicowy wymiany/DMI/sprężystości vs ciągły demag $|\mathbf{k}|$) oraz brak walidacji strefy Brillouina w kolumnach $1 \times 1 \times N_z$

- **Lokalizacja w kodzie (wszystkie trzy ścieżki FDM w dziedzinie częstotliwości):**
  1. **FDM Bloch Slab:** [bloch_slab.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-fdm-demag/src/bloch_slab.rs#L389-L391) oraz [linie 523–535](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-fdm-demag/src/bloch_slab.rs#L523-L535); runner [bloch_slab_eigen.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fdm/bloch_slab_eigen.rs#L110-L185).
  2. **FDM BDMM:** [field.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fdm/bdmm/field.rs#L97-L129).
  3. **FDM 1D-z Coupled Magnetoelastic / Piezoelectric Floquet (CPU i CUDA):** [floquet_dispersion_1d.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fdm/cpu/elastodynamics/floquet_dispersion_1d.cpp#L658) ([oraz linie 1343–1377](file:///home/kkingstoun/git/fullmag/fullmag/backends/fdm/cpu/elastodynamics/floquet_dispersion_1d.cpp#L1343-L1377)), `floquet_dispersion_1d.cu` oraz [spectral.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fdm/spectral.rs#L1538-L1597).
- **Mechanizm fizyczno-matematyczny:**
  We wszystkich trzech solverach jądro magnetostatyczne $G_{ij}(\mathbf{k})$ jest obliczane dla **ciągłego, nieograniczonego wektora falowego** $|\mathbf{k}| = \sqrt{k_x^2 + k_y^2}$, natomiast operatory różniczkowe w płaszczyźnie $(x, y)$ używają dyskretnych różnic skończonych drugiego rzędu:
  - **Wymiana (wszystkie 3 ścieżki):**
    $$\tilde{k}_{\text{FD}}^2(\mathbf{k}) = \frac{4}{\Delta x^2}\sin^2\!\left(\frac{k_x \Delta x}{2}\right) + \frac{4}{\Delta y^2}\sin^2\!\left(\frac{k_y \Delta y}{2}\right) = k^2\left(1 - \frac{(k\Delta)^2}{12} + \dots\right).$$
    Zaniżenie członu wymiennego względem ciągłego $k^2$ wynosi **`-8.1%` przy $k\Delta = 1$**, **`-18.9%` przy $k\Delta = \pi/2$** oraz **`-59.5%` przy $k\Delta = \pi$** (gdzie prędkość grupowa wymiany spada do $v_g = 0$!).
  - **DMI w FDM BDMM ([field.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fdm/bdmm/field.rs#L99)):**
    Używa centralnej różnicy pierwszej pochodnej $\tilde{k}_{\text{DMI}} = \frac{\sin(k\Delta)}{\Delta} = k\bigl(1 - \frac{(k\Delta)^2}{6} + \dots\bigr)$ — błąd jest **dwukrotnie większy niż dla wymiany**: **`-36.3%` przy $k\Delta = \pi/2$** i **całkowity zanik przesunięcia DMI (`0 Hz`, błąd `-100%`) na granicy strefy $k\Delta = \pi$**.
  - **Sprzężenie magnetosprężyste i akustyka w 1D-z Virieux ([floquet_dispersion_1d.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fdm/cpu/elastodynamics/floquet_dispersion_1d.cpp#L1343-L1377)):**
    Pochodna akustyczna $d_x = \frac{2i}{\Delta x}\sin(k_x \Delta x / 2)$ spłaszcza dyspersję fononów wysokiego $k_x$ ($\omega_{\text{ph}} \propto |\sin(k_x\Delta x/2)|$), a operator uśredniania na siatce naprzemiennej $\mu_x = \cos(k_x \Delta x / 2)$ **wygasza sprzężenie magnetosprężyste do zera** przy $k_x \Delta x \to \pi$, przesuwając i zamykając przerwę antykrzyżowania magnon–fonon przy wysokich częstotliwościach. *(Dodatkowo [spectral.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fdm/spectral.rs#L1418-L1449) pomija polowe rozkłady `ku_field`/`kc1_field` zależne od $z$ i nie przekazuje DMI do solvera 1D-z).*
  - **Krytyczna pułapka dla modeli kolumnowych $1 \times 1 \times N_z$:**
    W jednorodnej w płaszczyźnie warstwie modelowanej jako kolumna $N_x = 1, N_y = 1, N_z$ rozmiar komórki $\Delta x = L_x$ jest fizycznie arbitralnym rozmiarem pudła poziomego (często ustawianym przez użytkownika na $50\text{--}200\text{ nm}$). Ani [bloch_slab.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-fdm-demag/src/bloch_slab.rs#L523-L535), ani [spectral.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fdm/spectral.rs#L1538-L1597) **nie sprawdzają warunku Nyquista $|k_x| \le \pi/\Delta x$**! Dla $\Delta x = 100\text{ nm}$ już powyżej $k_x = 31.4\text{ rad}/\mu\text{m}$ człon wymienny i fononowy **zawracają ku zeru** ($\sin^2(k_x\Delta x/2)$ maleje!), podczas gdy człon demagnetyzacji nadal rośnie z ciągłym $|k_x|$, dając zupełnie niefizyczną krzywą dyspersji. W układzie $1 \times 1 \times N_z$ o ciągłej symetrii translacyjnej w $(x,y)$ brak jakiejkolwiek siatki poprzecznej oznacza, że operator w płaszczyźnie powinien używać dokładnego ciągłego symbolu $k_x^2 + k_y^2$ (lub co najmniej wymuszać $\Delta x, \Delta y \ll \pi / k_{\max}$).

---

### Kategoria C — Warunki brzegowe airboxa, profil grubościowy i aproksymacje podprzestrzeni

#### F5 [WYSOKI] — Brak $k$-zależnego warunku brzegowego airboxa dla falowodów 1D-periodycznych (`periodic_axis_count == 1`) i odbicia wyższych harmonicznych $\mathbf{G} \neq \mathbf{0}$

- **Lokalizacja w kodzie:**
  - [eigen_shared_domain_geometry.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_shared_domain_geometry.rs#L298-L327) (`shared_domain_modal_outer_boundary_for_k`).
  - [floquet_airbox_operator.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/floquet_airbox_operator.cpp#L688-L725).
- **Mechanizm:**
  1. Funkcja `shared_domain_modal_outer_boundary_for_k` włącza dokładny dla fali płaskiej warunek `("dtn_robin", |k_parallel|)` ($\partial_n \phi + |\mathbf{k}_\parallel|\phi = 0$) **wyłącznie wtedy, gdy `periodic_axis_count == 2`** (nieskończona warstwa 2D).
  2. Dla falowodu periodycznego w **jednej** osi (`periodic_axis_count == 1`, np. pasek magnetyczny wzdłuż $x$ z $k_x \neq 0$, otwarty w $y$ i $z$) funkcja wpada do gałęzi statycznej $k = 0$: `("robin", 4.0 / open_span)` lub `("robin_local", 0.0)` ($\partial_n \phi + \frac{2(\mathbf{r}\cdot\mathbf{n})}{r^2}\phi = 0$). Tymczasem potencjał magnetostatyczny modu o wektorze $k_x$ spełnia w przekroju poprzecznym zmodyfikowane równanie Helmholtza $(\nabla_\perp^2 - k_x^2)\phi = 0$ i zanika wykładniczo jak funkcja Bessela $K_m(|k_x| r_\perp) \sim r_\perp^{-1/2} e^{-|k_x| r_\perp}$ (asymptotyczna impedancja brzegowa $\beta \sim |k_x| + \frac{1}{2r_\perp}$, a nie $\propto 1/r_\perp$).
  3. Dla dwuosiowo periodycznych kryształów magnonicznych (np. sieci antykropek) skalarny warunek `dtn_robin` z jednym $\beta = |\mathbf{k}_\parallel|$ jest dokładny wyłącznie dla zerowej harmonicznej sieci odwrotnej $\mathbf{G} = \mathbf{0}$; wyższe harmoniczne Blocha zanikają z szybkością $|\mathbf{k}_\parallel + \mathbf{G}|$ i przy płytkim airboxie ulegają częściowemu odbiciu.
  4. Ponadto dla wymuszonego warunku Dirichleta (`poisson_dirichlet`) na skończonym airboxie $d_{\text{air}}$ (por. [finite-dirichlet-n0-dispersion.md](file:///home/kkingstoun/git/fullmag/fullmag/docs/physics/finite-dirichlet-n0-dispersion.md)) niski $k$ ($2 k d_{\text{air}} \lesssim 1$) podlega ekranowaniu $N_z(0) = \frac{2 d_{\text{air}}}{t + 2 d_{\text{air}}} < 1$, natomiast wysoki $k$ ($2 k d_{\text{air}} \gg 1$) widzi pełną przestrzeń otwartą, co zmienia nachylenie $\Delta f(k) = f(k) - f(0)$ względem wzoru otwartoprzestrzennego.

---

#### F6 [WYSOKI] — Nierozdzielony wykładniczy zanik potencjału $\phi(z) \propto e^{-|\mathbf{k}_\parallel||z|}$ w airboxie i po grubości warstwy oraz cicha degradacja $P_2 \to P_1$

- **Lokalizacja w kodzie:**
  - [eigen_shared_domain.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_shared_domain.rs#L1692-L1696) — warunki wyłączenia `MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P2`.
  - Przykłady i generatory siatek airboxa (`growth_rate = 1.3..2.2`, `layers = 1` dla cienkich warstw).
- **Mechanizm:**
  Skala zaniku potencjału magnetostatycznego w powietrzu i wewnątrz warstwy dla modu powierzchniowego Damon–Eshbacha wynosi $\ell_z(\mathbf{k}) = 1 / |\mathbf{k}_\parallel|$ (np. $\ell_z = 25\text{ nm}$ przy $40\text{ rad}/\mu\text{m}$ oraz $\ell_z = 10\text{ nm}$ przy $100\text{ rad}/\mu\text{m}$):
  1. Przy agresywnym stopniowaniu geometrycznym czworościanów w airboxie pierwsza i druga warstwa komórek nad interfejsem ferromagnetyka osiągają wysokość $h_{z,\text{air}} \gtrsim \ell_z(\mathbf{k})$, co przesztywnia operator Dirichleta-Neumanna energii pola rozproszonego przy wysokim $|\mathbf{k}|$.
  2. Siatki z `layers = 1` w ferromagnetyku wymuszają liniowy profil $\delta\mathbf{m}(z) \in P_1$ po grubości $t$. Dla grubszych warstw ($t \gtrsim 20\text{--}100\text{ nm}$) przy $|\mathbf{k}| t \gtrsim 1$ pojedyncza warstwa elementów P1 nie jest w stanie odwzorować wykładniczej lokalizacji powierzchniowej modu DE ($\propto e^{\pm |\mathbf{k}| z}$) ani profili kosinusowych modów PSSW ($n_z \ge 2$).
  3. Jeżeli siatka shared-domain zawiera elementy przejściowe `Pyramid5` lub więzy `scalar_potential_tie_pairs`, [eigen_shared_domain.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_shared_domain.rs#L1692-L1696) wyłącza flagę `POTENTIAL_ORDER_P2`, degradując potencjał skalarny z $P_2$ do $P_1$ i znacząco zwiększając błąd dyspersyjny dla średnich i wysokich $kh$.

---

#### F7 [WYSOKI] — Aproksymacja schodkowa (DG0 w $z$) w `bloch_slab.rs` oraz wariacyjne przesztywnienie przez ucięcie `BlochBasis(M, P)` w `fdm/bdmm`

- **Lokalizacja w kodzie:**
  - [bloch_slab.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-fdm-demag/src/bloch_slab.rs#L605-L636).
  - [spectrum.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fdm/bdmm/spectrum.rs#L49-L70), [linie 346–354](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fdm/bdmm/spectrum.rs#L346-L354) oraz [linie 458–475](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fdm/bdmm/spectrum.rs#L458-L475).
- **Mechanizm:**
  1. **Zerowanie wewnątrzwarstwowego sprzężenia chiralnego w `bloch_slab.rs`:**
     Każda komórka $\Delta z$ jest traktowana jako jednorodna podwarstwa (DG0). Z symetrii parzystości po grubości pojedynczej podwarstwy składowe mieszane tensora odmagnesowującego znikają tożsamościowo dla $i = j$: $N_{xz}^{(i,i)} = N_{yz}^{(i,i)} = 0$ ([bloch_slab.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-fdm-demag/src/bloch_slab.rs#L612-L622)). W konsekwencji dla siatki jednowarstwowej $N_z = 1$ mod DE nie wykazuje **żadnej** lokalizacji powierzchniowej ani hybrydyzacji DE–PSSW przy dowolnie dużym $kt$, a dla małego $N_z$ błąd odwzorowania profilu $e^{\pm kz}$ rośnie jak $\mathcal{O}\bigl((k\Delta z)^2\bigr)$, podczas gdy częstości odcięcia modów PSSW są zaniżone przez dyskretny operator wymiany w $z$: $\frac{4}{\Delta z^2}\sin^2\!\bigl(\frac{\pi p}{2 N_z}\bigr) < \bigl(\frac{\pi p}{t}\bigr)^2$.
  2. **Wariacyjne zawyżenie wysokich gałęzi i brak bramki pełnego residuum w FDM BDMM:**
     Limit `MAX_TANGENT_DIMENSION = 512` ([spectrum.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fdm/bdmm/spectrum.rs#L53)) wymusza rzutowanie Galerkina na bazę `BlochBasis(harmonics = M, thickness_modes = P)` złożoną z $P$ cosinusów DCT-II (spełniających warunek swobodnych spinów Neumanna, niepoprawny przy obecności DMI Roharta–Thiaville'a lub anizotropii powierzchniowej $K_s$). Gdy przy wysokim $k$ mod powierzchniowy DE lokalizuje się na głębokości $1/k \lesssim t / (\pi P)$, ucięta baza $P$ cosinusów wariacyjnie **przesztywnia (zawyża)** jego częstotliwość i całkowicie usuwa z widma gałęzie PSSW rzędu $p \ge P$. Dodatkowo `make_mode` ([spectrum.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fdm/bdmm/spectrum.rs#L460-L475)) odrzuca mody wyłącznie na podstawie residuum **wewnątrz podprzestrzeni** (`projected_residual <= 1e-7`), zapisując pełne residuum operatora `residual`, lecz **nie filtrując** po nim fałszywych, niezbieżnych wartości Ritza na górze widma!

---

### Kategoria D — Numeryczne solvery zagadnienia własnego dla wysokich częstotliwości $f$ (CPU SLEPc vs GPU cuDSS)

#### F8 [WYSOKI] — Gubienie modów wysokiego $f$ w solverze CPU Floquet SLEPc: rzadkie shifty, wyłączona bezwładność Sylvestera, zamrożone `ncv` przy `refill` oraz cicha akceptacja niekompletnego okna w trybie `best_effort`

- **Lokalizacja w kodzie:**
  - [window_partition.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/modal/window_partition.cpp#L40-L63) (`partition_modal_frequency_window`).
  - [production_cpu_modal_eigen.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/modal/production_cpu_modal_eigen.cpp#L38-L71), [linie 4850–4854](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/modal/production_cpu_modal_eigen.cpp#L4850-L4854) oraz [linie 5366–5382](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/modal/production_cpu_modal_eigen.cpp#L5366-L5382).
  - [floquet_modal_solver.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/modal/floquet_modal_solver.cpp#L8293-L8308) oraz [linie 9895–9924](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/modal/floquet_modal_solver.cpp#L9895-L9924).
  - [eigen_native_window.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_native_window.rs#L131-L145) i [eigen_policy.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_policy.rs#L83-L92).
- **Mechanizm (cztery sprzężone przyczyny gubienia wysokich gałęzi):**
  1. **Niedoszacowanie liczby podokien przy wysokim $f$:** `window_partition.cpp` dzieli okno $[f_{\min}, f_{\max}]$ według względnego kryterium $(f_{\max} - f_{\min}) / f_{\text{anchor}} \le 0.35$ i sztywnego sufitu `max_subwindow_count = 16`. Wysokie okno (np. $[15, 20]\text{ GHz}$, stosunek $5/15 = 0.33 < 0.35$) otrzymuje **tylko jeden punkt shiftu**, mimo że gęstość stanów magnonowych w 2D/3D rośnie na górze widma. Z kolei szerokie okno $[0, 40]\text{ GHz}$ jest ograniczone do 16 podokien.
  2. **Wyłączona certyfikacja bezwładności Sylvestera ($LDL^T$ MUMPS) dla małych komórek periodycznych i $\alpha > 0$:** w [production_cpu_modal_eigen.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/modal/production_cpu_modal_eigen.cpp#L4850-L4854) test liczby wartości własnych w oknie jest aktywny tylko dla `problem_is_hermitian && q_complex_dof_count > 256`. Typowe komórki elementarne cienkich warstw do obliczeń dyspersji $f(\mathbf{k})$ mają często $\le 128$ węzłów magnetycznych (`q_complex_dof_count <= 256`), więc solver **pomija certyfikację Sylvestera**!
  3. **Głodzenie podprzestrzeni Krylov-Schur przy dogęszczaniu (`refill`):** gdy podokno jest zbyt gęste i pętla `refill` w [floquet_modal_solver.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/modal/floquet_modal_solver.cpp#L8293-L8308) podwaja `current_nev`, rozmiar bazy **`ncv` pozostaje zamrożony**! `current_nev` natychmiast dobija do sufitu `ncv - 1` (pozostawiając tylko **jeden** wektor roboczy dla restartu Krylov-Schur), zbieżność wysokich modów załamuje się i podokno kończy ze statusem `"partial"`.
  4. **Cicha publikacja niekompletnego widma przez `best_effort`:** ponieważ runner domyślnie przekazuje `completeness_policy = BEST_EFFORT` ([eigen_native_window.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_native_window.rs#L131-L145)), funkcja `allow_best_effort_floquet_window_partial_completion` ([production_cpu_modal_eigen.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/modal/production_cpu_modal_eigen.cpp#L38-L71)) uznaje całe rozwiązanie za **`"ok"`**, jak tylko dolne podokna dostarczą łącznie `requested_mode_count` modów — **bezgłośnie porzucając brakujące gałęzie z górnych podokien częstotliwościowych**!
  *(Ponadto dla ścieżki `Full2x2` z pojedynczym targetem w `FrequencyWindow` bez podokien — [eigen_policy.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_policy.rs#L83-L92) — shift jest ustawiany w środku okna $\frac{1}{2}(f_{\min}+f_{\max})$, więc solver znajduje tylko `count` modów najbliższych środka okna, gubiąc gałęzie wysokiego $k$ blisko $f_{\max}$).*

---

#### F9 [WYSOKI] — Solver GPU cuDSS Augmented Ritz i fallback GPU SLEPc: agresywna deflacja Kryłowa `1e-4`, rosnąca martwa strefa `guard_hz` przy wysokim $f$ oraz brak przesunięcia częstotliwości $\mathcal{O}(\alpha^2)$

- **Lokalizacja w kodzie:**
  - [modal_augmented_window.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/modal_augmented_window.cpp#L30-L86) oraz [linia 342](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/modal_augmented_window.cpp#L342).
  - [modal_augmented_ritz.cu](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/modal_augmented_ritz.cu#L710-L712) i [modal_projected_pencil.cuh](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/modal_projected_pencil.cuh#L673).
  - [modal_eigen_solver.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/modal_eigen_solver.cpp#L2459-L2470).
  - [modal_petsc_slepc.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/modal_petsc_slepc.cpp#L3542) ([oraz linie 4022–4510](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/modal_petsc_slepc.cpp#L4022-L4510)).
- **Mechanizm:**
  1. **Ochrona przed zawyżeniem Ritza vs agresywna deflacja klastrów wysokiego $f$:** Solver GPU `cuDSS` (dostępny dla rzeczywistego symetrycznego $k = 0$) poprawnie weryfikuje pełne residuum operatora dla każdej pary Ritza i porównuje liczbę zaakceptowanych modów z bezwładnością Sylvestera, dzięki czemu nie publikuje fałszywych, wariacyjnie zawyżonych wartości Ritza. Jednak w `pre_normalize_krylov_columns` ([modal_augmented_ritz.cu](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/modal_augmented_ritz.cu#L710-L712)) kolumny o normie $< 10^{-4}\,\text{ref\_norm}$ są zerowane, a w `gram_orthonormalize_kernel` ([modal_projected_pencil.cuh](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/modal_projected_pencil.cuh#L673)) odrzucane są wartości własne macierzy Grama $\le 10^{-8}\lambda_{\max}$ (czyli wartości osobliwe $\le 10^{-4}\sigma_{\max}$!). Gdy shift $\sigma$ trafi bardzo blisko jednego modu w gęstym klastrze wysokich częstotliwości, dominujący wektor $(A - \sigma B)^{-1} B v$ osiąga wzmocnienie $> 10^4$ nad sąsiednimi modami w tym samym podoknie — sąsiednie kierunki zostają wycięte jako „zależne liniowo”, wymuszając lawinę bisekcji podokien (`cudss_window_subdivision_exhausted`).
  2. **Liniowo rosnąca ze skalą $f$ strefa martwa `guard_hz`:** szerokość bufora przy granicach podokna wynosi `guard_hz = max(relative_tol, 64*DBL_EPSILON) * f_edge` ([modal_augmented_window.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/modal_augmented_window.cpp#L30-L33)). Przy wysokich częstotliwościach ($20\text{--}50\text{ GHz}$) i głębokich bisekcjach mody leżące w pasie `guard_hz` mogą uniemożliwić zamknięcie bilansu Sylvestera. Dodatkowo `accept_block` sprawdza $B$-ortogonalność wyłącznie względem wcześniej zaakceptowanych wektorów, bez deduplikacji wewnątrz bieżącego bloku.
  3. **Wyłącznie perturbacyjne tłumienie Gilberta na GPU cuDSS:** [modal_eigen_solver.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/modal_eigen_solver.cpp#L2459-L2470) wymusza na ścieżce cuDSS przybliżenie perturbacyjne 1. rzędu ($\alpha = 0$ dla częstości $\text{Im}(\lambda) = \omega_0$). Pomija to dokładne przesunięcie częstotliwości $\mathcal{O}(\alpha^2)$ dla eliptycznej precesji:
     $$\omega(\alpha) = \frac{\omega_0}{\sqrt{1+\alpha^2}}\sqrt{1 - \alpha^2 \frac{(\Omega_{11} - \Omega_{22})^2}{4\omega_0^2}},$$
     widoczne przy większym tłumieniu $\alpha \gtrsim 0.05\text{--}0.1$.
  4. **Ograniczenia fallbacku GPU SLEPc (`modal_petsc_slepc.cpp`):** narzuca sztywny limit `count <= 64`, nie posiada certyfikacji Sylvestera i używa preconditionera AMG (`BoomerAMG`) budowanego wyłącznie z podbloku magnetycznego, którego zbieżność dla układów nieokreślonych $A - \sigma B$ pogarsza się przy wysokich przesunięciach $\sigma = \omega^2$.

---

### Kategoria E — Postprocessing (`FourierProjection`, `BDMM`), nakładki analityczne Control Room UI i bramki walidacyjne

#### F10 [WYSOKI] — Węzłowa kwadratura punktowa w `FourierProjection` oraz artefakty poszerzenia widma $I(\mathbf{k}, f)$ na stromych gałęziach wymiennych ($\propto k^2$)

- **Lokalizacja w kodzie:**
  - [eigen_output.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_output.rs#L4839-L4840) oraz [linie 5226–5326](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_output.rs#L5226-L5326).
  - [trajectory_postprocessing_native.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_postprocessing_native.rs#L754-L767) (`execute_fem_dispersion`).
  - [trajectory_postprocessing.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_postprocessing.rs#L7019-L7045) (`OrthogonalAveragingMode::CoherentMagnetization`).
  - [dispersionModel.ts](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/analysis-dispersion/dispersionModel.ts#L2953-L3136) (`buildFourierDispersionHeatmap`, `getDefaultFourierDispersionHeatmap`) oraz [dispersionStore.ts](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/analysis-dispersion/dispersionStore.ts#L171-L173).
- **Mechanizm:**
  1. **Suma faz punktowych zamiast całki elementowej P1 w `FourierProjection`:**
     `eigen_output.rs` oblicza transformatę przestrzenną modu przez dyskretną sumę w węzłach $\sum_a V_a\,\delta\mathbf{m}_a\,e^{-i\mathbf{k}\cdot\mathbf{r}_a}$ ze skupionymi objętościami $V_a = \sum_{e \ni a} V_e / 4$, zamiast dokładnej całki po czworościanach $\sum_e \int_{T_e} \bigl(\sum_a \delta\mathbf{m}_a N_a(\mathbf{r})\bigr) e^{-i\mathbf{k}\cdot\mathbf{r}}\,dV$. Pominięcie czynnika kształtu elementu P1 wprowadza błąd kwadratury $\mathcal{O}\bigl((k h_e)^2\bigr)$, brak tłumienia aliasingu dla wysokich $|\mathbf{k}|$ oraz szum dyfrakcyjny na siatkach niestrukturalnych. *(Dodatkowo w trajektoriowym NUDFT `execute_fem_dispersion` przy braku `req.weights` używane są równe wagi `1.0 / n_nodes` zamiast objętości $V_a$, co sztucznie wzmacnia gęsto posiatkowane krawędzie, a w trajektoriowym FFT FDM domyślne uśrednianie `CoherentMagnetization` po grubości i szerokości dokładnie wygasza do zera wszystkie antysymetryczne mody PSSW $n_z = 1, 3, \dots$ i nieparzyste mody falowodowe!).*
  2. **Rozpad stromych gałęzi wysokiego $k$ i niespójność kernela w `buildFourierDispersionHeatmap`:**
     Odstęp częstotliwościowy sąsiednich modów stojących w skończonej próbce rośnie na gałęzi wymiennej liniowo z $k$: $\delta f_m \approx \frac{\partial f}{\partial k}\frac{\pi}{L_x} \propto k$. Dla $L_x = 2.3\;\mu\text{m}$ przy $k_x = 35\text{ rad}/\mu\text{m}$ odstęp $\delta f_m \approx 0.19\text{ GHz}$ jest ponad $12\times$ większy od domyślnego rozmycia Gaussa `0.015 GHz` w `dispersionStore.ts`, przez co wysoka część gałęzi rozpada się na izolowane wyspy słabsze o $5\text{--}15\text{ dB}$ od spiętrzonych modów niskiego $k$. Z kolei `getDefaultFourierDispersionHeatmap` używa niespójnego domyślnego kernela **Lorentza z $\Gamma = 0.04\text{ GHz}$**, którego ciężkie ogony oraz dodatnia krzywizna $f''(k) > 0$ przesuwają maksimum pionowego przekroju $I(k = \text{const}, f)$ w górę na stromych odcinkach paraboli wymiennej. Ponadto dwuwymiarowa siatka `FourierProjection.plane` jest w `buildFourierDispersionHeatmap` spłaszczana do łamanej 1D z przeskokami rastrowania.

---

#### F11 [WYSOKI] — Rozbieżność wyroczni analitycznych w kodzie i Control Room UI względem fizyki 3D przy wysokich $\mathbf{k}$ i $f$

- **Lokalizacja w kodzie:**
  - [eigen.py](file:///home/kkingstoun/git/fullmag/fullmag/packages/fullmag-py/src/fullmag/model/eigen.py#L272-L335) (`ThinFilmDEBVDispersionValidation` — tylko `kalinikos_slab_n0`) oraz [eigen_path_guards.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_path_guards.rs#L402-L503).
  - [useDispersionSessionSync.ts](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/analysis-dispersion/useDispersionSessionSync.ts#L170-L174) — nadpisywanie modelu na `"ks_diagonal"`.
  - [FourierDispersionSpectrumCard.tsx](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/analysis-dispersion/components/FourierDispersionSpectrumCard.tsx#L275-L288) oraz [dispersionExport.ts](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/analysis-dispersion/dispersionExport.ts#L539-L578).
  - [magnonicsPhysics.ts](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/shared/domain/analysis/magnonicsPhysics.ts#L1130-L1304) (`ks_matrix`) oraz [DispersionRightToolPanels.tsx](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/analysis-dispersion/components/DispersionRightToolPanels.tsx#L1181-L1185).
- **Mechanizm (dlaczego sama krzywa analityczna w UI / skryptach odbiega od dokładnej fizyki 3D przy wysokim $k$ i $f$):**
  1. **Brak macierzy hybrydyzacji DE–PSSW (`ks_diagonal` vs `ks_matrix`):**
     Zarówno `kalinikos_slab_n0` w backendzie, jak i domyślny model `ks_diagonal` w UI (wymuszany przy każdej synchronizacji ze studium w `useDispersionSessionSync.ts:171`!) zakładają jednorodny profil modu $n = 0$ po grubości i ignorują wyrazy pozadiagonalne $P_{nn'}$ oraz chiralne sprzężenie powierzchniowe $Q_{nn'}$ z modami stojącymi po grubości (PSSW, $n \ge 1$). W warstwach o umiarkowanej i większej grubości ($d \gtrsim 20\text{--}100\text{ nm}$) dla wyższych $kd \gtrsim 0.5$ i wyższych częstotliwości gałąź powierzchniowa DE krzyżuje się z modami PSSW $n = 1, 2, \dots$: pełny solver 3D oraz macierzowy model `ks_matrix` otwierają w tych miejscach szerokie przerwy antykrzyżowań (avoided crossings), podczas gdy `ks_diagonal` biegnie prosto bez hybrydyzacji, rozjeżdżając się nawet o **$> 2\text{ GHz}$** (co potwierdza sam test jednostkowy [magnonicsPhysics.test.ts](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/shared/domain/analysis/magnonicsPhysics.test.ts#L443-L445): `18.42 GHz` dla `ks_matrix` vs `20.78 GHz` dla `ks_diagonal` przy $k_y = 40.36\text{ rad}/\mu\text{m}, d = 50\text{ nm}$!). Co więcej, sam `ks_matrix` w UI jest obcięty do `max={6}` modów bazowych, wymusza swobodne warunki brzegowe $\kappa_n = n\pi/d$ (ignorując `pinningMode`) i nie uwzględnia `fdmCellSizeNm`.
  2. **Pominięcie więzów skończonego falowodu ($B_{\text{demag}}$, $k_{\perp,0}$) i wyższych podpasm na karcie `FourierDispersionSpectrumCard.tsx`:**
     W przeciwieństwie do `Dispersion1DCutCard`, główna karta widma FEM `FourierDispersionSpectrumCard.tsx:275-288` nie wywołuje `resolveWaveguideConfinement(...)`, lecz liczy pojedynczą krzywą `evalDispersionFreqGHz(..., material, 0, ...)` dla **nieskończonej warstwy** ($k_\perp = 0$, bez statycznego pola odmagnesowującego paska $B_{\text{demag}} = -\frac{2}{\pi}\mu_0 M_s \arctan(d/w)$ i bez parzystych podpasm szerokościowych $n_y = 2, 4, \dots$ oraz PSSW $n_z \ge 1$). W skończonym falowodzie (np. `2300 × 700 nm`) widmo Fouriera wzdłuż osi $x$ ($k_y = 0$) zawiera silny sygnał wszystkich parzystych modów poprzecznych o wyższych częstotliwościach $f\bigl(\sqrt{k_x^2 + k_{y,m}^2}\bigr)$, które nie mają na wykresie swoich odpowiedników analitycznych.
  3. **Uwaga nt. opóźnienia elektrodynamicznego Maxwella (retardacji):**
     Wszystkie solvery częstotliwościowe Fullmaga są ściśle magnetostatyczne ($\mathbf{H}_d = -\nabla\phi$; moduł [dispersive_nep.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/dispersive_nep/dispersive_nep.cpp#L1-L120) realizuje nieliniowe sprzężenie magnon–polaron z akustyką, a nie pełną falę elektromagnetyczną). Brak retardacji Maxwella wpływa jednak wyłącznie na obszar w pobliżu linii światła $k \lesssim \frac{\omega\sqrt{\varepsilon_r}}{c} \sim 10^2\text{--}10^3\text{ rad/m}$ ($10^{-4}\text{--}10^{-3}\text{ rad}/\mu\text{m}$), a **nie** na reżim wysokich magnonowych wektorów falowych $k \sim 10^6\text{--}10^8\text{ rad/m}$ ($1\text{--}100\text{ rad}/\mu\text{m}$).

---

#### F12 [ŚREDNI] — Zniekształcenia osi wektora falowego i wyższych stref Brillouina na wykresach `BlochDispersionBandCard` oraz `bdmmDispersion`

- **Lokalizacja w kodzie:**
  - [BlochDispersionBandCard.tsx](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/analysis-dispersion/components/BlochDispersionBandCard.tsx#L54-L78).
  - [bdmmDispersion.ts](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/analysis-eigensolve/bdmmDispersion.ts#L76-L93) oraz [linie 126–146](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/analysis-eigensolve/bdmmDispersion.ts#L126-L146).
- **Mechanizm:**
  1. Dla niekolinearnych ścieżek strefy Brillouina (np. $\Gamma \to X \to M \to \Gamma$) `BlochDispersionBandCard` przełącza oś X na indeks kategoryczny `sampleIndex = 0, 1, 2, ...` zamiast fizycznej długości ścieżki `kCoordRadPerUm` ($s$), ściskając odcinek przekątniowy $M \to \Gamma$ o czynnik $\sqrt{2}$ i nie wyświetla żadnej krzywej analitycznej.
  2. W `buildFemBdmmPlotPoints` (`bdmmDispersion.ts:142`) amplitudy wyższych stref Brillouina $\mathbf{G} \neq \mathbf{0}$ są odkładane nad zredukowaną współrzędną pierwszej strefy `mode.pathS * 1e-6` zamiast nad rozłożonym wektorem $|\mathbf{q} + \mathbf{G}|$.
  3. W `buildBdmmPlotPoints` (`bdmmDispersion.ts:90`) dla FDM BDMM oś X jest na sztywno rzutowana na `harmonic.kRadPerM[0]` ($k_x$), co zwija dowolną dyspersję wzdłuż osi $y$ ($k_x = 0, k_y \neq 0$) do pojedynczej pionowej linii $k_x = 0$. Ponadto powyżej `20 000` punktów obie funkcje odrzucają punkty nieważonym operatorem modulo `index++ % stride !== 0` przed posortowaniem po wadze spektralnej `strength`.

---

#### F13 [ŚREDNI] — Śledzenie gałęzi przy antykrzyżowaniach, deduplikacja modów zdegenerowanych oraz ścieżka legacy `eigen_operator.rs`

- **Lokalizacja w kodzie:**
  - [bdmm.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-plan/src/bdmm.rs#L494) i [fem_bdmm.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-plan/src/fem_bdmm.rs#L179) — blokada konfiguracji `mode_tracking` (`overlap_floor = 0.50` w [tracking.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/eigen/tracking.rs#L95-L160)).
  - [mode_deduplication.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/modal/mode_deduplication.cpp#L274-L298) i [mode_filter.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/modal/mode_filter.cpp#L10-L28).
  - [eigen_operator.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_operator.rs#L865-L892).
- **Mechanizm:**
  - Przy ostrych antykrzyżowaniach wysokiego $f$ (np. DE $\leftrightarrow$ PSSW lub magnon $\leftrightarrow$ fonon) charakter wektora własnego obraca się o $\sim 90^\circ$ na jednym kroku $\Delta k$, przez co przekrycie spada poniżej sztywnego progu `overlap_floor = 0.50`, powodując zrywanie lub zamianę indeksów gałęzi.
  - `mode_deduplication.cpp` skleja różne mody z sąsiednich podokien przy `collinearity >= 0.90` (kąt do $25.8^\circ$ w podprzestrzeni zdegenerowanej!) lub po samej bliskości częstotliwości $\le 10^{-8}$, gdy wektory nie są jeszcze zmaterializowane.
  - Niewspółdzielona ścieżka zapasowa `eigen_operator.rs` (używana np. przy `include_demag = False` poza shared-domain) nie zawiera dynamicznego demagu, obcina `dot(m, h_eff).max(0.0)` i w `add_dmi_scalar_complex` zawiera niefizyczny izotropowy czynnik `(k_x + k_y)`.

---

#### F14 [WYSOKI] — Brak pokrycia reżimu wysokiego $\mathbf{k}$ / wysokiego $k d$ z wielowarstwowym 3D demagiem w bramkach walidacyjnych

Przegląd wszystkich testów w `crates/`, `tests/` i `scripts/` wykazał, że obecne bramki regresyjne nie chronią dokładności wysokiego $\mathbf{k}$:

| Bramka / Test | Lokalizacja | Zakres $k$ i $k d$ | Ograniczenie walidacji |
| :--- | :--- | :--- | :--- |
| `ThinFilmDEBVDispersionValidation` | [eigen.py](file:///home/kkingstoun/git/fullmag/fullmag/packages/fullmag-py/src/fullmag/model/eigen.py#L278-L280), [fem_eigenmodes_dispersion_de_bv_low_k.py](file:///home/kkingstoun/git/fullmag/fullmag/examples/fem_eigenmodes_dispersion_de_bv_low_k.py#L67-L75) | $\|k\| \le 3\text{ rad}/\mu\text{m}$, $kd \le 0.06$ | Tylko bardzo niskie $k$, luźna tolerancja `10%`, model `kalinikos_slab_n0` |
| Benchmark COMSOL Nonzero-$k$ | [validate_comsol_dispersion_scientific_gate.py](file:///home/kkingstoun/git/fullmag/fullmag/scripts/validate_comsol_dispersion_scientific_gate.py#L61-L65) | $k \le 22.2\text{ rad}/\mu\text{m}$ ($kd \le 0.22$); punkt KS tylko w $k = 10\text{ rad}/\mu\text{m}$ | Status `proposed_not_executed` / `NOT VERIFIED` w `parameters.json` |
| `fem_eigen.rs` / `frequency_domain.rs` | [fem_eigen.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/tests/physics_validation/fem_eigen.rs#L148-L340) | $k_x$ do $50\text{ rad}/\mu\text{m}$ | `include_demag: false` (sześcian 8-węzłowy), testuje wyłącznie symetrię $f(+k)=f(-k)$ i znak DMI |
| `gruszecki_periodic_dispersion.rs` & `fdm_bloch_slab_eigen.py` | [gruszecki_periodic_dispersion.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-engine/tests/gruszecki_periodic_dispersion.rs#L14-L121), [check_fdm_bloch_slab_eigen.py](file:///home/kkingstoun/git/fullmag/fullmag/examples/validation/check_fdm_bloch_slab_eigen.py#L16-L95) | $k$ do $65\text{--}98\text{ rad}/\mu\text{m}$ | Siatka **1-warstwowa $N_z = 1$** testowana przeciwko **własnemu dyskretnemu** symbolowi różnicowemu $\sin^2(k\Delta/2)$ zamiast ciągłej analityki 3D |
| Kwalifikacja zbieżności siatki CoFeB P2 | [capability-matrix-v0.md](file:///home/kkingstoun/git/fullmag/fullmag/docs/specs/capability-matrix-v0.md#L1200-L1203) | $\|k_x\| \le 40\text{ rad}/\mu\text{m}$ | Jawnie oznaczona `NOT VERIFIED` (zbieżność po gęstości siatki i warstwach grubościowych nieprzeprowadzona) |

---

## 5. Rekomendowany plan naprawczy (P0 / P1 / P2)

### Priorytet P0 — Usunięcie głównych błędów fizyczno-numerycznych wysokiego $\mathbf{k}$ i ucięć widma

1. **Spójny wariacyjnie ołówek Galerkina P1/P2 dla `open_airbox_k0` (naprawa F1):**
   - W [eigen_shared_domain.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_shared_domain.rs#L1697-L1700) i [poisson_airbox_shared_domain.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp#L5246-L5367) umożliwić (i ustawić jako domyślny dla studiów dyspersyjnych) **spójny masowo ołówek Galerkina** (`CONSISTENT_GALERKIN_LLG` obok spójnego `R-2`), albo spójną projekcję operatora demagu na bazę biortogonalną/skupioną, eliminując asymetryczne tłumienie magnetostatyki czynnikiem $\operatorname{sinc}^4(kh/2)$ i kradzież sztywności wymiany $-\frac{1}{3}M_s h_{xy}^2 k^2$.
2. **Pełne sformułowanie obwiedni Blocha `shifted_envelope` $(\nabla - i\mathbf{k})$ dla 3D FEM Floquet i FEM BDMM (naprawa F2):**
   - Rozszerzyć istniejący w [floquet_bloch_scalar.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/floquet_bloch_scalar.cpp#L348-L474) i [floquet_waveguide_cross_section.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/floquet_waveguide_cross_section.cpp#L150-L230) operator przesuniętego gradientu $(\nabla - i\mathbf{k})$ na pełny 3D ołówek magnetyczno-powietrzny $(\mathbf{u}_{\mathbf{k}}, \widetilde{\phi}_{\mathbf{k}})$ z warunkami periodycznymi bez skoku fazy na szwie ($\mathbf{u}_{\mathbf{k}}(\mathbf{r}+\mathbf{L}) = \mathbf{u}_{\mathbf{k}}(\mathbf{r})$).
   - Eliminuje to jednocześnie: (a) błąd interpolacji fali nośnej $e^{-i\mathbf{k}\cdot\mathbf{r}}$ wewnątrz elementów P1 (dla jednorodnej warstwy daje dokładne $k^2$ i dokładne liniowe DMI $i\mathbf{k}$ dla dowolnie dużego $|\mathbf{k}|$!), (b) składanie strefy Brillouina w jednorodnych komórkach dla $|\mathbf{k}\cdot\mathbf{L}| > \pi$ oraz (c) niespójność między szwami bocznymi a warunkiem `dtn_robin` $\beta = |\mathbf{k}_\parallel|$.
3. **Ciągły symbol płaszczyznowy w kolumnach $1 \times 1 \times N_z$ FDM oraz strażnik strefy Brillouina (naprawa F4):**
   - W układach translacyjnie niezmienniczych $1 \times 1 \times N_z$ ([bloch_slab.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-fdm-demag/src/bloch_slab.rs#L389-L391) oraz [floquet_dispersion_1d.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fdm/cpu/elastodynamics/floquet_dispersion_1d.cpp#L658)) używać dokładnego ciągłego symbolu różniczkowego $k_x^2 + k_y^2$ oraz ciągłego $i k_x$ w płaszczyźnie (gdzie siatka $1 \times 1$ nie reprezentuje periodycznej struktury dyskretnej, lecz jednorodną warstwę ciągłą!).
   - Dla rzeczywistych siatek wielokomórkowych $N_x > 1$ lub $N_y > 1$ dodać walidację $|k_\alpha| \le \pi / \Delta\alpha$ (lub jawne ostrzeżenie o wejściu w reżim dyspersji kratowej powyżej $k\Delta \gtrsim 0.5$).
4. **Detekcja i preflight nasycenia budżetu `plan.count` w `FourierProjection` (naprawa F3):**
   - W artefakcie `eigen_fourier_spectrum.v2.json` i w nagłówku `FourierDispersionSpectrumCard` publikować wyraźne ostrzeżenie `SPECTRUM TRUNCATED AT f_last < f_max`, gdy najwyższy znaleziony mod kończy się istotnie poniżej `frequency_max` (lub gdy certyfikat Sylvestera w oknie wykazuje `certified_count > returned_count`), oraz zaktualizować `count` / `frequency_max` w przykładach CoFeB odpowiednio do zakresu $k_x \in [-40, 40]\text{ rad}/\mu\text{m}$.

### Priorytet P1 — Zupełność okien wysokiego $f$, warunki brzegowe 1D i dokładność nakładek analitycznych UI

5. **Zupełność okien częstotliwościowych CPU Floquet SLEPc i GPU cuDSS (naprawa F8 i F9):**
   - Włączyć certyfikację bezwładności Sylvestera ($LDL^T$ MUMPS) w [production_cpu_modal_eigen.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/modal/production_cpu_modal_eigen.cpp#L4850-L4854) także dla małych układów `q_complex_dof_count <= 256` (gdzie faktoryzacja LU/LDL jest wręcz najtańsza!).
   - W pętli `refill` ([floquet_modal_solver.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/modal/floquet_modal_solver.cpp#L8293-L8308)) skalować `ncv = max(2 * current_nev + 16, current_nev + 32)` proporcjonalnie do zwiększanego `current_nev` oraz nie nadawać statusu `"ok"` przy niezamkniętych górnych podoknach bez jawnej flagi `truncated_high_frequency_subwindows: true`.
   - Zagęścić partycjonowanie wysokich okien w `window_partition.cpp` na podstawie oszacowania gęstości modów Weyla (zamiast samego względnego ułamka $\Delta f / f_{\text{anchor}} \le 0.35$ i limitu 16 podokien).
   - Na GPU cuDSS złagodzić próg cięcia kolumn Kryłowa/Grama (`1e-4` / `1e-8` $\to$ `1e-7` / `1e-13` w FP64 z reortogonalizacją) oraz dodać korekcję $\mathcal{O}(\alpha^2)$ lub zespolony mały ołówek rzutowany dla niezerowego $\alpha$.
6. **Warunek brzegowy airboxa dla falowodów 1D-periodycznych i kontrola siatki pionowej (naprawa F5 i F6):**
   - W [eigen_shared_domain_geometry.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_shared_domain_geometry.rs#L298-L327) dla `periodic_axis_count == 1` zastosować asymptotyczny warunek zmodyfikowanego równania Helmholtza $\beta(k_\parallel, r_\perp) = \sqrt{k_\parallel^2 + (1 / r_\perp)^2}$ (lub odpowiednik $K_1(|k_\parallel|r_\perp)/K_0(|k_\parallel|r_\perp)$) zamiast statycznego Robina z $k = 0$.
   - Dodać w preflight diagnostykę rozdzielczości pionowej $k_{\max} h_{z,\text{air},0} \lesssim 0.5$ oraz $k_{\max} (t / N_z) \lesssim 0.5$, a przy degradacji `POTENTIAL_ORDER_P2 -> P1` zapisywać ostrzeżenie w provenance.
7. **Wielomodowa analityka `ks_matrix` i więzy falowodowe w Control Room UI (naprawa F11 i F12):**
   - W [useDispersionSessionSync.ts](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/analysis-dispersion/useDispersionSessionSync.ts#L170-L174) przestać nadpisywać wybór modelu na `"ks_diagonal"` (lub automatycznie wybierać `"ks_matrix"` gdy $k_{\max} d \ge 0.3$).
   - W [FourierDispersionSpectrumCard.tsx](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/analysis-dispersion/components/FourierDispersionSpectrumCard.tsx#L275-L288) uwzględnić `resolveWaveguideConfinement(material, pathKind)` ($B_{\text{demag}}$, $k_{\perp,0}$) oraz opcjonalne renderowanie parzystych podpasm szerokościowych $n_y = 2, 4, \dots$ i modów PSSW $n_z \ge 1$.
   - Naprawić oś fizycznej długości drogi $s$ w `BlochDispersionBandCard.tsx` oraz rozłożone współrzędne $\mathbf{q} + \mathbf{G}$ i kierunek rzutu $\mathbf{k}$ w `bdmmDispersion.ts`.

### Priorytet P2 — Dokładna całka elementowa w `FourierProjection`, BDMM i bramki naukowe wysokiego $k d$

8. **Dokładna całka elementowa P1 w `FourierProjection` (naprawa F10):**
   - Zastąpić sumę punktową $V_a e^{-i\mathbf{k}\cdot\mathbf{r}_a}$ w [eigen_output.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/eigen_output.rs#L5226-L5326) analityczną całką liniowych funkcji kształtu na czworościanie $\int_{T_e} N_a(\mathbf{r}) e^{-i\mathbf{k}\cdot\mathbf{r}}\,dV$, eliminując aliasing i szum niestrukturalnej siatki przy wysokim $|\mathbf{k}|$.
9. **Bramka pełnego residuum w FDM BDMM i rozkład wielostrefowy FEM BDMM (naprawa F2c, F7b, F13):**
   - W [spectrum.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fdm/bdmm/spectrum.rs#L460-L475) filtrować lub oznaczać mody o dużym pełnym `residual` (poza podprzestrzenią `BlochBasis`), rozszerzyć siatkę harmonicznych w `eigen_bdmm.rs` na pełne pudło $[-M, M]^d$ oraz odblokować konfigurację `mode_tracking` w `bdmm.rs` / `fem_bdmm.rs`.
10. **Bramka walidacyjna wysokiego $k d$ (naprawa F14):**
    - Dodać do zestawu walidacyjnego test zbieżności wielowarstwowego ($N_z \ge 4$) solvera 3D FEM i FDM Bloch Slab w reżimie dipolowo-wymiennym $k d \in [0.5, 2.5]$ przeciwko pełnej macierzowej wyroczni Kalinikosa–Slavina (`ks_matrix` / [thin_film_thickness_oracle.py](file:///home/kkingstoun/git/fullmag/fullmag/scripts/thin_film_thickness_oracle.py#L19-L121)) oraz wariantowi ze skończonym airboxem ([finite_dirichlet_thin_film_oracle.py](file:///home/kkingstoun/git/fullmag/fullmag/scripts/finite_dirichlet_thin_film_oracle.py#L98-L160)).

---

## 6. Status wdrożonych poprawek (2026-12-19)

W ramach naprawy wyaudytowanych błędów wysokich częstotliwości i wysokich wektorów falowych wdrożono i zweryfikowano następujące zmiany (przy pełnym zachowaniu zamrożonych kontraktów architektury `ADR-0031`, `0830` oraz `0852`):

1. **Natywny solver modalny FEM CPU (SLEPc) i GPU (cuDSS) — naprawa F8 i F9 (`ada7309ad`):**
   - W `backends/fem/cpu/frequency_domain/window_partition.cpp` dodano skalowanie liczby podokien shift-and-invert po budżecie żądanych modów (`ceil_div_count(requested_mode_count, 12)`) oraz oczekiwanej gęstości widmowej w wąskich względnie oknach wysokiego $f$ (`relative_width <= 0.35`).
   - W `backends/fem/cpu/frequency_domain/modal/floquet_modal_solver.cpp` zwiększono bazowy rozmiar podprzestrzeni Kryłowa `initial_ncv` do `4 * initial_nev` (z podłogą `32`, zachowując kontrakt stałego `ncv` między iteracjami `refill`).
   - W `backends/fem/cpu/frequency_domain/mode_filter.cpp` dodano tolerancję numeryczną `64 * DBL_EPSILON * max(1, |bound|)` na krańcach okna częstotliwościowego, zapobiegającą odrzucaniu dokładnych modów brzegowych po konwersji $\omega / (2\pi)$.
   - W `backends/fem/gpu/frequency_domain/modal_augmented_window.cpp`, `modal_augmented_ritz.cu` i `backends/fem/gpu/cuda/frequency_domain/modal_projected_pencil.cuh` uzależniono margines akceptacji podokien od rzeczywistego certyfikowanego residuum wstecznego (z limitem `5%` szerokości okna), dodano wewnątrzblokową deduplikację wektorów współliniowych (`cos > 0.999`) i poluzowano progi deflacji Grama/DGKS w FP64 (`1e-4 -> 1e-6`, `1e-8 -> 1e-11`).
2. **Warunki brzegowe airboxa DtN/Robina, FEM BDMM, DMI skalarne i diagnostyka Fouriera — naprawa F2b, F2c, F3, F5, F7a i F13 (`2423d86ee`):**
   - W `crates/fullmag-runner/src/fem/eigen_shared_domain_geometry.rs` złożono wektor falowy zewnętrznego warunku `dtn_robin` dla warstw 2D-periodycznych do pierwszej strefy Brillouina $|\mathbf{q}_\parallel|$ (z automatycznym przejściem w `pure_neumann` w punktach sieci odwrotnej $\mathbf{k} = \mathbf{G}$, spójnie z reprezentacją pełnego pola `ADR-0031`), a dla falowodów 1D-periodycznych wprowadzono skalowanie zmodyfikowanego równania Helmholtza $\beta = \sqrt{q_\parallel^2 + \beta_0^2}$.
   - W `crates/fullmag-runner/src/fem/eigen_bdmm.rs` i `crates/fullmag-api/src/accepted_bdmm_worker.rs` rozszerzono rzutowanie harmonicznych Blocha na pełną drugą powłokę sieci odwrotnej ($\sum_j |n_j| \le 2$, w tym strefy drugiego rzędu $\pm 2$ i przekątne $(\pm 1, \pm 1)$), a w `crates/fullmag-ir`, `crates/fullmag-plan/src/fem_bdmm.rs` i `packages/fullmag-py` odblokowano konfigurację `mode_tracking` dla pełnobazowego FEM BDMM.
   - W `crates/fullmag-runner/src/fem/eigen_operator.rs` zastąpiono izotropową sumę $(k_x + k_y)$ w zapasowej ścieżce skalarnego DMI fizycznymi regułami wyboru kierunkowego Moon et al. $(\bar{\mathbf{m}}_0 \times \hat{\mathbf{n}}_{\text{int}})\cdot\mathbf{k}$ oraz $\bar{\mathbf{m}}_0 \cdot \mathbf{k}$.
   - W `crates/fullmag-runner/src/fdm/spectral.rs` podpięto niejednorodne pola anizotropii komórkowej (`ku_field`, `ku2_field`, `kc1_field`, `kc2_field`, `kc3_field`) w obniżaniu 1D-z sprzężonej płyty magnetoelastycznej/piezoelektrycznej.
   - W `crates/fullmag-runner/src/fem/eigen_output.rs` dodano publikację pól `solved_mode_count`, `requested_mode_count`, `window_frequency_max_hz`, `highest_mode_frequency_hz` i `spectrum_truncated_by_mode_count` w `eigen/fourier_spectrum.v2.json` oraz zwiększono budżety modów i sufit okna w przykładach dyspersji CoFeB.
3. **Modele analityczne, więzy falowodowe i osie wykresów w Control Room UI — naprawa F11 i F12 (`ad72659b8`):**
   - W `magnonicsPhysics.ts`, `DispersionRightToolPanels.tsx` i `dispersionModel.ts` podniesiono limit bazy `ks_matrix` do `N = 16`, dodano pełną macierzową obsługę więzów `pinningMode === "pinned"` (baza sinusowa $P_{nm}, Q_{nm}$) oraz uwzględniono dyskretny symbol wymiany FDM `evalEffectiveExchangeK2` w `ks_matrix` i `saf_bilayer` (wraz ze zgodnym eksportem Pythona).
   - W `useDispersionSessionSync.ts` zastąpiono sztywne wymuszanie `ks_diagonal` automatycznym wyborem wielomodowego `ks_matrix` dla warstw o grubości $d \ge 15\text{ nm}$.
   - W `FourierDispersionSpectrumCard.tsx` zastosowano `resolveWaveguideConfinement` dla aktywnej szerokości paska (pole odmagnesowania i kwantyzacja poprzeczna $k_{\perp,0} = \pi / w_{\text{eff}}$), dodano opcjonalne gałęzie drugorzędne (podpasmo poprzeczne i PSSW) oraz baner ostrzegawczy przy `spectrum_truncated_by_mode_count === true`.
   - W `BlochDispersionBandCard.tsx` przywrócono fizyczną oś długości drogi `kCoordRadPerUm` ze znacznikami punktów wysokiej symetrii dla niekolinearnych ścieżek strefy Brillouina oraz dodano nakładkę analityczną, a w `bdmmDispersion.ts` naprawiono rzutowanie dyspersji wzdłuż osi $y$, rozwijanie wyższych stref Brillouina FEM BDMM i priorytetyzację najsilniejszych pików przy próbkowaniu powyżej limitu wykresu.
4. **Świadomie zachowane niezmienniki kontraktowe:**
   - Zgodnie z `ADR-0031` dla pełnych komórek 3D zachowano reprezentację pełnego pola `full_field_phase_constrained` ze szwami $C(\mathbf{k})$ (bez nakładania przesuniętego gradientu $(\nabla - i\mathbf{k})$ na pełne pole).
   - Zgodnie z notą `0830` dla `open_airbox_k0` zachowano flagę `LUMPED_NODAL_LLG` gwarantującą dokładną zgodność z dyskretnym węzłowym jakobianem LLG w dziedzinie czasu i stacjonarność zrelaksowanych stanów skończonych próbek.
   - Zgodnie z notą `0852` w `bloch_slab.rs` zachowano dyskretny symbol różnicowy 2. rzędu zapewniający ścisłą parzystość z siatką FDM.
