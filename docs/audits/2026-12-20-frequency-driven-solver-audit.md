# Audyt techniczny i fizyczny solvera `frequency-driven` w Fullmag (`FrequencyResponse`, `DrivenFRC`, `FloquetHill`)

- **Data audytu:** `2026-12-20`
- **Badany stan repozytorium:** gałąź `master`, commit `4feb6bfcccce91468557c90a0dbbf3777117732d`
- **Tryb pracy:** audyt tylko do odczytu (`read-only` względem źródeł solverów, runnera, planera, API, Pythona i UI)
- **Zakres:** wszystkie aktywne realizacje wymuszonej odpowiedzi częstotliwościowej w Fullmag — liniowy solver `FrequencyResponse` (**FEM CPU**, **FEM GPU cuDSS / Krylov**, **sprzężony FEM magnon–polaron**, **sprzężony FDM 3D Virieux**, ścieżki walidacyjne `dense_reference` / `modal_response` oraz czasowe `SpinWaveResponse`), nieliniowy solver `DrivenFRC` (`DrivenOrbit` HBM + PALC) i stabilność `FloquetHill` (**FEM CPU** i **FEM GPU**), warstwa Python DSL / `ProblemIR` / planera / runnera / anten / API oraz Control Room UI i bramki walidacyjne.

---

## 1. Streszczenie wykonawcze

Celem audytu była pełna weryfikacja poprawności fizycznej, matematycznej, numerycznej i kontraktowej solverów wymuszonej odpowiedzi częstotliwościowej (`frequency-driven`) w Fullmag, analogicznie do wcześniejszego audytu eigensolvera ([2026-12-19-eigensolver-dispersion-audit.md](file:///home/kkingstoun/git/fullmag/fullmag/docs/audits/2026-12-19-eigensolver-dispersion-audit.md)).

### Najważniejsze wnioski

1. **Czysto-magnetyczny liniowy solver FEM `FrequencyResponse` (CPU GMRES, GPU Krylov i GPU cuDSS) posiada obecnie 5 defektów KRYTYCZNYCH (`FD1`–`FD5`), które uniemożliwiają traktowanie jego wyników jako poprawnych fizycznie:**
   - **Globalna inwersja znaku układu liniowego (`FD1`):** Rust buduje prawą stronę LLG $b = -\gamma_0 P_T(\mathbf{m}_0 \times \mathbf{h}_{\text{rf}})$ dla kanonicznego równania $(i\omega M - K) q = +b$, natomiast wszystkie trzy natywne solvery C++/CUDA (CPU GMRES, GPU Krylov, GPU cuDSS) oraz `dense_driven_response` rozwiązują układ **$(K - i\omega M) q = +b$** — dokładną negację układu fizycznego! Powoduje to odwrócenie fazy o $180^\circ$, ujemną podatność statyczną $\chi_{xx}(0) = -1/H_0 < 0$ i odwrócony znak $\operatorname{Im}\chi$.
   - **Zepsuty operator wymiany (`FD2`):** we wszystkich liniowych torach czysto-magnetycznych FEM [frequency_response.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/frequency_response.rs#L5183-L5272) wstawia na każdą krawędź siatki surową stałą $A_{\text{ex}}\;[\mathrm{J/m}]$ (np. $1.3\times 10^{-11}$) bez całki $\int \nabla N_i \cdot \nabla N_j\,dV$, bez $\frac{2}{\mu_0 M_s V_i}$ (**błąd skali $\sim 10^{16}\text{--}10^{20}\times$**) i z **odwrotnym znakiem** (`+s(q_i - R_{ij}q_j)` względem ujemnego Zeemana `-h_parallel * q`). Wymiana jest efektywnie wyzerowana (a po korekcie skali obniżałaby częstość fali spinowej zamiast ją podnosić).
   - **Brak członu statycznego pola równowagowego $-(\mathbf{m}_0 \cdot \mathbf{H}_{\text{eff},0})\delta\mathbf{m}$ poza Zeemanem (`FD3`):** w [anisotropy_operator.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/anisotropy_operator.cpp#L73-L84), w demagnetyzacji oraz w DMI całkowicie pominięto człon równowagowy. Dla FMR wzdłuż osi łatwej ($\mathbf{m}_0 \parallel \mathbf{u}$) anizotropia jednoosiowa daje dokładnie **zero** przesunięcia (błąd $10\text{--}40\text{ GHz}$ dla PMA/CoFeB); dla cienkiej warstwy nasyconej prostopadle ($\mathbf{m}_0 \parallel \hat{\mathbf{n}}$) demagnetyzacja daje zero zamiast $-M_s$ (dla Py w $1.5\text{ T}$: solver zwraca $42\text{ GHz}$ zamiast $14\text{ GHz}$, błąd $+300\%$); dla kuli daje fałszywe $+\frac{1}{3}M_s$.
   - **Błędna projekcja obserwabli na moment $b$ zamiast pola $\mathbf{h}_{\text{rf}}$ (`FD4`):** [driven_response_solver.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/driven_response_solver.cpp#L6707-L6846) liczy $\chi$ i $P_{\text{abs}}$ przez iloczyn $q \cdot b^*$ (gdzie $b \perp \mathbf{h}_{\text{rf}}$ i ma jednostkę $\mathrm{s}^{-1}$). W rezultacie: (a) $\chi$ mierzy ortogonalną składową Halla zamiast diagonalnej, jest zaniżone o czynnik **$1/\gamma_0 \approx 4.52 \times 10^{-6}\;\mathrm{s/m}$** mimo etykiety `"dimensionless_si_susceptibility": true`, a (b) **`absorbed_power_density` jest ujemna poniżej rezonansu, przechodzi dokładnie przez ZERO w rezonansie FMR i ma niepoprawne jednostki $\mathrm{T\cdot s^{-2}}$**.
   - **Cichy fallback z wymuszonego GPU do zabawkowego oscylatora harmonicznego CPU (`FD5`):** gdy `build_native_production_gpu_payload` zwróci `None` (np. dla $K_{u2}$, $K_{c1..3}$, pól przestrzennych, `k_sampling = Path`, $A_{\text{ex}} \le 0$ lub błędnego `region_id`) i `!has_requested_dmi`, standardowy runner (`artifact_identity.is_none()`) bez błędu przechodzi do diagonalnego oscylatora $(K - \omega^2 M + i\omega C)x = f$ na CPU.
   - **Dlaczego CI i testy tego nie wykryły (`FD18`):** jedyny test fizyczny makrospinu w CI (`production_rf_payload_matches_macrospin_gyromagnetic_susceptibility`) rozwiązuje ręcznie wpisaną poprawną macierz $2\times 2$ $(i\omega M - K)q = b$ w Rust bez wywołania C++/CUDA, natomiast testy C++/CUDA sprawdzają wyłącznie zgodność algebraiczną ze sobą nawzajem (gdzie wszystkie tory powielają te same błędy `FD1`–`FD4`).

2. **Sprzężone solvery magnetoelastyczne (`include_mechanics=true` — FEM magnon–polaron oraz FDM 3D Virieux) mają poprawny rdzeń matematyczno-fizyczny:**
   - W przeciwieństwie do czysto-magnetycznego FEM, zarówno [magnon_polaron_pencil.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/magnon_polaron/magnon_polaron_pencil.cpp#L1577-L1595), jak i [floquet_dispersion_1d.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fdm/cpu/elastodynamics/floquet_dispersion_1d.cpp#L4585-L4848) poprawnie implementują konwencję `exp(+i omega t)`, pełny bezwymiarowy $3\times 3$ tensor podatności $\chi_{ij}$ z $\operatorname{Im}\chi_{jj} < 0$, dodatnią moc $P_{\text{abs}} > 0\;[\mathrm{W}]$, właściwą wymianę oraz statyczne $H_{\text{demag},0}$. Nadal jednak **cicho ignorują** `SpatialRfProfile` (oraz pola przestrzenne anizotropii w FDM, `FD14`). Czysto-magnetyczne `FrequencyResponse` na FDM CPU/GPU jest jawnie odrzucane jako nieobsługiwane.

3. **Nieliniowy solver `DrivenFRC` (HBM + PALC) i stabilność `FloquetHill` (FEM CPU i GPU) są poprawne w małej skali, lecz ograniczone ścianą skalowania, błędem modów podwojenia okresu na GPU i dużymi lukami parytetu (`FD11`–`FD13`):**
   - Mapa Lamberta, residuum Gilberta, de-aliasing $M_t \ge 4K+1$, przesunięta certyfikacja $+0.37$ oraz konstrukcja kowariantnej macierzy Hilla są matematycznie poprawne.
   - **Ściana skalowania (`FD11`):** CPU `DrivenFRC` stosuje gęsty LU tylko do `128` DOF (skończone — maks. 5–21 spinów!) / `384` DOF (periodyczne), przełączając się wyżej na całkowicie **nieprekondycjonowany `PCNONE` `MatMFFD` GMRES** (`rtol=1e-3`), który ulega stagnacji; GPU `DrivenFRC` i `FloquetHill` używają wyłącznie gęstych faktoryzacji $O(N^3)$ (`cusolverDnDgetrf`/`Xgeev`) z buforami $O(M_t N_{\text{spins}}^2)$; CPU `FloquetHill` ma twardy limit `D <= 512`.
   - **Błąd GPU `FloquetHill` (`FD12`):** przedwczesne obcięcie listy indeksów przed deduplikacją replik czasowych powoduje fałszywe odrzucanie (`convergence_rejected`) fizycznych modów **niestabilności parametrycznej / podwojenia okresu** ($\langle h \rangle = \pm 0.5$); dodatkowo CPU i GPU zwracają różne permutacje wykładników.
   - **Luki fizyki i parytetu (`FD13`):** GPU `DrivenFRC`/`FloquetHill` odrzuca DMI, BEM, Robin, P1 Airbox i spójną masę wymiany na siatkach skończonych; oba tory (CPU i GPU) nie obsługują przestrzennie niejednorodnego pola RF ani anteny.

4. **Control Room UI i Python DSL mają krytyczne rozjazdy znaków, nielegalne opcje formularzy oraz brak diagnostyki (`FD6`, `FD7`, `FD16`, `FD17`):**
   - UI (`spectroscopyFitting.ts`) liczy `powerAbs = Math.max(0, 2π f Im(χ))` bez sprawdzania `time_convention`, **zerując moc absorbowaną** dla danych `exp(+iωt)`, podczas gdy nakładka modalna/antenowa (`computeAntennaCouplingWeights`) używa odwrotnej konwencji `exp(-iωt)` (`FD6`).
   - `FrequencyResponseStageSpec.tsx` używa domyślnej obserwabli `"spatial_average_m"` oraz opcji `"absorbed_power"` i `"port_impedance"`, które nie istnieją w Python `SaveResponse` ani w Rust `ResponseObservableIR` (`FD7`), emituje niepoprawne `periodic_1d`/`periodic_2d`, nie posiada `"gpu_sparse_direct"` (cicho zamieniając go na `"auto"`), nie ma kontrolek polityki solvera ani `SpatialRfProfile`, nie wyświetla żadnej diagnostyki solvera (fallback, rezydua, brak zbieżności) i całkowicie brakuje w UI oraz OpenAPI obsługi `DrivenFRC` i `FloquetStability`.

---

## 2. Architektura i inwentarz ścieżek solvera `frequency-driven`

```mermaid
flowchart TD
    DSL["Python DSL / ProblemIR (FrequencyResponse, DrivenFrc, FloquetStability, SpinWaveResponse)"]
    PLAN["fullmag-plan (fem.rs, fdm.rs, lib.rs, antenna_*)"]
    DSL --> PLAN

    PLAN -->|"FEM pure magnetic (include_mechanics=false)"| FR_FEM["crates/fullmag-runner/src/frequency_response.rs"]
    PLAN -->|"FEM coupled (include_mechanics=true)"| MP_FEM["FEM Magnon-Polaron (magnon_polaron.rs / MKL PARDISO / cuDSS)"]
    PLAN -->|"FDM coupled (include_mechanics=true)"| MP_FDM["FDM 3D Virieux Harmonic (fdm/spectral.rs / MKL PARDISO / cuDSS)"]
    PLAN -->|"FDM pure magnetic"| FDM_REJ["Odrzucone w plannerze (not executable)"]
    PLAN -->|"FEM DrivenFrc (2B) & FloquetStability"| NL_FEM["Nonlinear HBM + PALC + FloquetHill (driven_frc.rs / floquet_stability.rs)"]

    FR_FEM -->|"CPU GMRES"| CPU_DR["driven_response_solver.cpp -> production_cpu_driven_response.cpp"]
    FR_FEM -->|"GPU auto / gpu_sparse_direct"| GPU_CUDSS["driven_response_cudss.cpp (cuDSS CUDA_C_64F)"]
    FR_FEM -->|"GPU Krylov (no-demag / fallback)"| GPU_KR["driven_response_gpu.cu (device Krylov / host GMRES + H2D/D2H)"]
    FR_FEM -->|"Fallback gdy payload=None & !artifact_identity"| TOY_CPU["Diagonalny oscylator (K - w^2 M + iwC)x=f (response_block_real.rs)"]

    NL_FEM -->|"FEM CPU"| NL_CPU["driven_orbit.cpp (PETSc SNES) / floquet_hill.cpp (SLEPc LAPACK)"]
    NL_FEM -->|"FEM GPU"| NL_GPU["driven_orbit.cu (cuSOLVER dense LU) / floquet_hill.cu (cuSOLVER Xgeev)"]

    CPU_DR --> UI["Control Room UI (analysis-resonance / analysis-plots / FrequencyResponseStageSpec)"]
    GPU_CUDSS --> UI
    MP_FEM --> UI
    MP_FDM --> UI
    TOY_CPU --> UI
```

### 2.1. Inwentarz realizacji w 4 torach (FEM/FDM × CPU/GPU)

| Ścieżka / Produkt | Realizacja CPU / GPU | Rozwiązywane równanie w kodzie | Status techniczny i główne ryzyko |
| :--- | :--- | :--- | :--- |
| **Liniowy czysto-magnetyczny FEM `FrequencyResponse`** | **FEM CPU** (`production_cpu_driven_response.cpp`, matrix-free GMRES); **FEM GPU** (`driven_response_cudss.cpp` cuDSS LU; `driven_response_gpu.cu` Krylov) | **Błędne:** $(K - i\sigma\omega M) q = +b$ z grafowym $A_{\text{ex}}$ i bez $H_{\text{eff},0}$ | **Krytyczne błędy fizyczne `FD1`–`FD5`**, luki P2/Ruiz w cuDSS (`FD8`), wyłączony prekondycjoner na otwartych brzegach i H2D/D2H w GPU Krylov (`FD9`) |
| **Walidacyjny `dense_reference` / `modal_response`** | **FEM CPU** (`dense_driven_response.cpp`, `modal_response.cpp`, limit $\le 16$ DOF; Rust `response_block_real.rs`) | C++: $(K - i\omega M) q = +b$ (ignoruje `phase_convention`); Rust: $(K - \omega^2 M + i\omega C)x = f$ (nie-LLG!) | `FD1`, `FD5`, `FD10`: zabawka walidacyjna, w `modal_response.cpp` niepoprawna dla układów żyrotropowych/niehermitowskich; w `fmr.rs` sprzeczna konwencja fazowa |
| **Sprzężony FEM `FrequencyResponse` (`include_mechanics=true`)** | **FEM CPU** (`oneMKL PARDISO`) i **FEM GPU** (`cuDSS`) — [magnon_polaron.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/magnon_polaron.rs#L920-L1175) | Poprawne sprzężone blokowo $(A_{mm}(\omega), A_{mu}, A_{um}, A_{uu}(\omega))$ dla `exp(+i omega t)` | Rdzeń fizyczny i obserwable **poprawne**; cicho ignoruje `SpatialRfProfile`, `mtj_interfaces` i `EquilibriumSourceIR` (`FD14`) |
| **Sprzężony FDM `FrequencyResponse` (`include_mechanics=true`)** | **FDM CPU** (`oneMKL PARDISO mtype=13`) i **FDM GPU** (`cuDSS`, bez fallbacku CPU) — [fdm/spectral.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fdm/spectral.rs#L2088-L2960) | Poprawny 3D Virieux Harmonic Balance ($k = \mathbf{0}$, FP64, $\le 512$ komórek FM z Newellem) | Rdzeń fizyczny i obserwable **poprawne**; cicho ignoruje `SpatialRfProfile` i przestrzenne pola anizotropii (`FD14`); brak $k \neq 0$, DMI i PML |
| **Czysto-magnetyczny FDM `FrequencyResponse`** | **FDM CPU / FDM GPU** | Brak — jawnie odrzucane w [fullmag-plan/src/lib.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-plan/src/lib.rs#L590-L603) | `UNSUPPORTED` (poprawny fail-closed) |
| **Nieliniowy `DrivenFRC` (2B HBM + PALC)** | **FEM CPU** (`driven_orbit.cpp`, PETSc SNES); **FEM GPU** (`driven_orbit.cu`, `harmonic_balance.cu`, cuSOLVER dense LU); FDM odrzucony | Pełne nieliniowe LLG Gilberta na sferze (mapa Lamberta + AFT/DFT + PALC) | Poprawne równania w małej skali; ściana skalowania (`FD11`), luki parytetu GPU (brak DMI/BEM/P1/consistent finite, `FD13`), brak niejednorodnego RF i brak UI (`FD17`) |
| **Nieliniowa stabilność `FloquetHill`** | **FEM CPU** (`floquet_hill.cpp`, SLEPc `EPSLAPACK`, $D \le 512$); **FEM GPU** (`floquet_hill.cu`, `cusolverDnXgeev`); FDM odrzucony | Macierz Hilla $L_{h,h'} = \hat{A}_{h-h'} - i h \omega I$ z transportem równoległym bazy stycznej | Poprawna konstrukcja operatora; błąd odrzucania modów podwojenia okresu na GPU i rozbieżność permutacji CPU↔GPU (`FD12`), ściana skalowania (`FD11`) |
| **Czasowe `SpinWaveResponse` i `RfFrequencySweep`** | **FEM & FDM** (`spin_wave_response.rs`, `mtj_sweeps.rs`) | Integracja czasowa LLG + FFT ze sprzężeniem (`exp(+i omega t)`) | Nie jest solverem w dziedzinie częstotliwości; `spin_wave_response` błędnie sumuje wielokierunkowe drive'y i nie wyznacza FWHM (`FD15`); `finite_k` odrzucone na FDM |

### 2.2. Status wcześniejszych audytów z lipca 2026 (`backends/fem/include/frequency_domain/docs/audyt_*.md`)

- **Zamknięte od lipca 2026:** samowystarczalność nagłówka [driven_response_solver.hpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/include/frequency_domain/driven_response_solver.hpp), jawne typy bazowe `uint32_t` enumów, dodanie `absolute_tolerance` i `phase_convention`, bezalokacyjny `solver_progress_json` oraz wdrożenie bezpośredniego toru GPU cuDSS z jednorazową analizą symboliczną i certyfikacją rezyduum na GPU.
- **Nadal OTWARTE i zmaterializowane jako obecne krytyczne defekty:**
  1. Pozostawienie prymitywnej krawędzi grafowej `TangentOperatorEdgeBlock` ze skalarem `stiffness` $\to$ doprowadziło bezpośrednio do **`FD2`**.
  2. Niespójność znaku równania z komentarzem `(i omega B - L) q = f` $\to$ **`FD1`**.
  3. Brak rozdzielenia pola RF $\mathbf{h}_{\text{rf}}\;[\mathrm{A/m}]$ od wektora momentu $b = -\gamma_0(\mathbf{m}_0 \times \mathbf{h}_{\text{rf}})\;[\mathrm{s}^{-1}]$ $\to$ **`FD4`**.
  4. Dwa równoległe C++ API (`frequency_domain_contract.cpp` obok `driven_response_solver.cpp`) oraz niepodpięte silniki (`full_coupled_field_split_engine.cpp`, `cpu_sparse_direct_engine.cpp`, `floquet_airbox_operator.cpp`).
  5. Host-orchestrated GMRES + kopiowanie H2D/D2H + CPU `M q` pod etykietą `production_gpu`, gdy aktywny jest demag bez cuDSS $\to$ **`FD9`**.

---

## 3. Weryfikacja konwencji fizycznych, obserwabli i macierzy obniżenia `ProblemIR`

### 3.1. Dowód algebraiczny równania liniowego LLG i porównanie z kodem

W kanonicznej konwencji fazorowej Fullmaga ([0700-frequency-domain-linearized-llg.md](file:///home/kkingstoun/git/fullmag/fullmag/docs/physics/0700-frequency-domain-linearized-llg.md#L23-L63), [0831-fem-dynamic-pencil-modal-response-and-krylov.md](file:///home/kkingstoun/git/fullmag/fullmag/docs/physics/0831-fem-dynamic-pencil-modal-response-and-krylov.md#L58-L114)):

$$\mathbf{m}(\mathbf{r}, t) = \mathbf{m}_0(\mathbf{r}) + \operatorname{Re}\!\left[\delta\mathbf{m}(\mathbf{r})\,e^{+i\omega t}\right], \qquad \delta\mathbf{m} = q_1 \mathbf{e}_1 + q_2 \mathbf{e}_2, \qquad \mathbf{e}_1 \times \mathbf{e}_2 = \mathbf{m}_0.$$

Zlinearyzowane równanie Gilberta LLG wokół stanu równowagi $\mathbf{m}_0 \times \mathbf{H}_{\text{eff},0} = \mathbf{0}$ przyjmuje postać:

$$\underbrace{\frac{d\delta\mathbf{m}}{dt} - \alpha\,\mathbf{m}_0 \times \frac{d\delta\mathbf{m}}{dt}}_{+i\omega\,M q} = \underbrace{-\gamma_0\,\mathbf{m}_0 \times \bigl[\delta\mathbf{H}_{\text{eff}}(\delta\mathbf{m}) - (\mathbf{m}_0 \cdot \mathbf{H}_{\text{eff},0})\,\delta\mathbf{m}\bigr]}_{K q} + \underbrace{\bigl[-\gamma_0\,\mathbf{m}_0 \times \mathbf{h}_{\text{rf}}\bigr]}_{b},$$

gdzie w bazie $(\mathbf{e}_1, \mathbf{e}_2)$ ($\mathbf{m}_0 \times \mathbf{e}_1 = \mathbf{e}_2$, $\mathbf{m}_0 \times \mathbf{e}_2 = -\mathbf{e}_1$):
- $M = \begin{pmatrix} 1 & \alpha \\ -\alpha & 1 \end{pmatrix}$ — zweryfikowane jako **poprawne** w [operator_terms.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/operator_terms.cpp#L693-L694), [driven_response_gpu.cu](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/cuda/frequency_domain/driven_response_gpu.cu#L647-L648) i [driven_response_cudss.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/driven_response_cudss.cpp#L1141-L1148).
- $b = (+\gamma_0 h_2,\; -\gamma_0 h_1)^T$ — zweryfikowane jako **poprawne** w [frequency_response.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/frequency_response.rs#L3684-L3685).
- Dla makrospinu ($\mathbf{m}_0 = \hat{\mathbf{z}}, \mathbf{H}_0 = H_0 \hat{\mathbf{z}}, \omega_0 = \gamma_0 H_0 > 0$): $\mathbf{H}_{\text{lin}} = (-H_0 q_1, -H_0 q_2)$ ([zeeman_operator.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/zeeman_operator.cpp#L69-L72)) oraz $K = \begin{pmatrix} 0 & -\omega_0 \\ \omega_0 & 0 \end{pmatrix}$ ([operator_terms.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/operator_terms.cpp#L573-L574)).

Stąd poprawne równanie wymuszone brzmi:

$$(i\omega M - K)\,q = +b \iff (K - i\omega M)\,q = -b,$$

dając dla $\mathbf{h}_{\text{rf}} = h_x \hat{\mathbf{x}}$ poprawną podatność pasywną:

$$\chi_{xx}(\omega) = \frac{M_s q_1}{h_x} = \frac{\gamma_0 M_s (\omega_0 + i\alpha\omega)}{\omega_0^2 - (1 + \alpha^2)\omega^2 + 2i\alpha\omega\omega_0}, \qquad \chi_{xx}(0) = +\frac{M_s}{H_0} > 0, \qquad \operatorname{Im}\chi_{xx}(\omega_0) = -\frac{M_s}{2\alpha H_0} < 0,$$

oraz dodatnią gęstość pochłanianej mocy:

$$p_{\text{abs}}(\omega) = -\frac{1}{2}\omega\mu_0\,\operatorname{Im}\!\left(\frac{1}{V_{\text{mag}}}\int_{V_{\text{mag}}} M_s\,\delta\mathbf{m}\cdot\mathbf{h}_{\text{rf}}^*\,dV\right) = -\frac{1}{2}\omega\mu_0 |h_x|^2 \operatorname{Im}\chi_{xx}(\omega) > 0.$$

### 3.2. Zestawienie obserwabli we wszystkich torach

| Ścieżka solvera | Konwencja fazowa (kod vs manifest) | Znak $\delta\mathbf{m}(\omega)$ | Podatność $\chi(\omega)$ | Moc zaabsorbowana $P_{\text{abs}}(\omega)$ | Ocena fizyczna |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Czysto-magnetyczny FEM produkcyjny** (`driven_response_solver.cpp`, `driven_response_cudss.cpp`) | Kod: $e^{+i\omega t}$ (hardcoded `ExpIOmegaT`); wzór mocy ignoruje `phase_convention` | **ODWRÓCONY** ($-q_{\text{phys}}$) | $\frac{\sum M_s q \cdot b^*}{\sum |b|^2}$ — rzut na $b \perp \mathbf{h}_{\text{rf}}$ (składowa Halla), błąd $1/\gamma_0$, brak $V_a$, fałszywa etykieta SI | $+\frac{1}{2}\mu_0\omega\operatorname{Im}\frac{\sum M_s q\cdot b^*}{2N}$ — **UJEMNA** poniżej rezonansu, **0 w rezonansie**, jednostki $\mathrm{T\cdot s^{-2}}$ | **BŁĘDNY (`FD1`, `FD4`)** |
| **Sprzężony FEM magnon–polaron** ([magnon_polaron.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/magnon_polaron.rs#L1079-L1171)) | Kod i manifest: `exp_plus_i_omega_t` | **POPRAWNY** | Pełny $3\times 3$ $\chi_{ij} = \frac{1}{\mu_0 V_{\text{mag}}} f_i^H q^{(j)}$, ważony $M_s(\mathbf{r})$ i kwadraturą FEM, bezwymiarowe SI, $\operatorname{Im}\chi_{jj} < 0$ | $-\frac{1}{2}\omega\operatorname{Im}(f^H x) > 0\;[\mathrm{W}]$, $p_{\text{abs}} = P_{\text{abs}}/V_{\text{active}}\;[\mathrm{W/m^3}]$ | **POPRAWNY** (ignoruje `SpatialRfProfile`) |
| **Sprzężony FDM 3D Virieux** ([fdm/spectral.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fdm/spectral.rs#L2786-L2800)) | Kod i manifest: `exp_plus_i_omega_t` | **POPRAWNY** | Pełny $3\times 3$ $\chi_{ij} = \frac{1}{\mu_0 V_{\text{mag}}} f_i^H q^{(j)}$ ($V_{\text{mag}} = N_{\text{fm}} V_c$), bezwymiarowe SI, $\operatorname{Im}\chi_{jj} < 0$ | $+\frac{1}{2}\omega\operatorname{Im}(x^H f) > 0\;[\mathrm{W}]$, $p_{\text{abs}} = P_{\text{abs}}/V_{\text{active}}\;[\mathrm{W/m^3}]$ | **POPRAWNY** (ignoruje `SpatialRfProfile` i pola anizotropii) |
| **FEM Dense Validation** ([response_block_real.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/eigen/response_block_real.rs#L305-L428), [fmr.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/eigen/artifacts/fmr.rs#L1194-L1397)) | Kod: $e^{+i\omega t}$; Manifest (`fmr.rs:1397`): **`exp_minus_i_omega_t` (SPRZECZNOŚĆ)** | Zabawkowy oscylator $(K-\omega^2 M + i\omega C)x = f$ | $\frac{f^H x}{\|f\|^2}$, bez $M_s$ i $V$, nie-LLG | $-\frac{1}{2}\omega\operatorname{Im}(f^H x) > 0$, brak $\mu_0, M_s, V$ mimo etykiety `"W/m^3"` | **BŁĘDNY (`FD5`, `FD15`)** |
| **Czasowe `SpinWaveResponse`** ([spin_wave_response.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/spin_wave_response.rs#L174-L251)) | FFT z `-im` $\Rightarrow e^{+i\omega t}$ | Czasowe LLG | $|\delta\bar{m}(\omega)/h_{\text{rf}}(\omega)|\;[\mathrm{m/A}]$ (bez $M_s$) | Brak | Częściowy (błąd sumowania wielokierunkowych drive'ów, brak FWHM) |

### 3.3. Macierz pokrycia oddziaływań `ProblemIR`

| Oddziaływanie / Pole `ProblemIR` | Czysty FEM liniowy (CPU / GPU cuDSS / GPU Krylov) | Sprzężony FEM (`include_mechanics=true`) | Sprzężony FDM (`include_mechanics=true`) | Nieliniowy `DrivenFRC` / `FloquetHill` (CPU vs GPU) |
| :--- | :--- | :--- | :--- | :--- |
| **Zeeman (`H_ext`)** | Tak (błąd znaku `FD1`); brak `StaticFieldMap` | Tak | Tak (+ `StaticFieldMap`) | Tak (jednorodny; `regional_drives` odrzucone) |
| **Wymiana (`A_ex`)** | **Zepsuta (`FD2`)**; `a_field` **cicho ignorowane** | Poprawna FEM + `nodal_aex` | Poprawna 3D + `a_field` | CPU: lumped & consistent; GPU: skończ. **tylko lumped**, okres. oba |
| **Anizotropia jednoosiowa `Ku1`** | **Zepsuta (`FD3`)** — 0 Hz dla $\mathbf{m}_0 \parallel \mathbf{u}$ | Poprawna + `nodal_ku` | Poprawna skalarna; **`ku_field` cicho ignorowane** | CPU i GPU: Tak ($K_{u1}, K_{u2}$, osie nodalne) |
| **`Ku2`, kubiczna `Kc1..3`, pola `ku_field`/`kc*_field`** | Zwraca `None` $\to$ **cichy fallback do oscylatora CPU (`FD5`)** | Poprawna + pola węzłowe | Skalarne OK; **pola przestrzenne cicho ignorowane** | CPU i GPU: Tak (uwaga: brak spójności na szwach periodycznych `FD12`) |
| **DMI (interfacial / bulk)** | CPU P1 tet4 **bez `H_DMI(m0)` (`FD3`)**; GPU **zablokowane w runnerze** mimo kodu C++/CUDA; **`dind/dbulk_field` cicho ignorowane** | Odrzucone fail-closed | Odrzucone fail-closed | CPU (skończ./$\Gamma$): Tak; CPU ($Q \neq 0$) i **GPU**: **NIE** (odrzucone) |
| **Demagnetyzacja** | **Brak `H_demag(m0)` (`FD3`)**; cuDSS tylko Poisson (bez FEM/BEM, P2 periodic popsuty `FD8`); `floquet_airbox` zablokowane | Poprawna (`h_demag0_soa`) | Poprawny 3D Newell ($\le 512$ FM, brak PBC) | CPU: wszystkie (Airbox P1/P2, Robin, BEM); GPU: **tylko Airbox Dirichlet P2** (gęsty LU, $\le 1024$ przy $Q\neq 0$, jednorodne $M_s$) |
| **MTJ / RKKY / SAF / Exchange bias / iPMA / VCMA** | **`mtj_interfaces` cicho porzucone** (`fem.rs:9435-9497`) | **Cicho porzucone** | Odrzucone / brak | CPU (skończ./$\Gamma$): Tak; GPU i $Q \neq 0$: **NIE** |
| **Przestrzenny RF (`SpatialRfProfile`) / Anteny** | `GaussianSpot` w C++ (ale etykieta `"uniform_field"`); **`field_drives`/`solved_antenna_drives` cicho ignorowane** | **Cicho ignorowane** | `SpatialRfProfile` **cicho ignorowane**; `field_drives` odrzucone | **Brak** (wyłącznie jednorodne wektory `h_c, h_s`) |
| **STT / SOT / `frozen_spins` / `problem.temperature`** | STT/SOT odrzucone; **`frozen_spins` i `temperature` cicho ignorowane** | j.w. | Odrzucone fail-closed | Odrzucone fail-closed |

---

## 4. Szczegółowa analiza wykrytych błędów i defektów

### Kategoria A — Krytyczne błędy fizyczne i algebraiczne w czysto-magnetycznym liniowym solverze FEM

#### FD1 [KRYTYCZNY] — Globalna inwersja znaku układu liniowego $(K - i\omega M) q = +b$ zamiast $(i\omega M - K) q = +b$
- **Lokalizacja w kodzie:**
  - Prawa strona: [frequency_response.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/frequency_response.rs#L3679-L3698) (`rhs_e1 = gamma0 * h2; rhs_e2 = -gamma0 * h1`, tj. $+b = -\gamma_0 P_T(\mathbf{m}_0 \times \mathbf{h}_{\text{rf}})$) i [excitation.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/excitation.cpp#L138-L150).
  - Równanie rozwiązywane w C++/CUDA:
    - [driven_response_solver.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/driven_response_solver.cpp#L4717-L4775) (`out_l[i] = -stiffness[i]`, `out_b_alpha[i] = -mass[i]`) + [linearized_dynamic_pencil.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/linearized_dynamic_pencil.cpp#L21) (`out_real = -sign*omega*b_imag - l_real = K q_r + omega M q_i`, `out_imag = sign*omega*b_real - l_imag = K q_i - omega M q_r`).
    - [production_cpu_driven_response.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/production_cpu_driven_response.cpp#L600-L640) (`K q_r + omega M q_i`, `K q_i - omega M q_r`).
    - [driven_response_cudss.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/driven_response_cudss.cpp#L1141-L1148), [linie 1925–1965](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/driven_response_cudss.cpp#L1925-L1965) + [driven_response_cudss_kernels.cu](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/driven_response_cudss_kernels.cu#L158) (`base.y - omega * coeff`).
    - [driven_response_gpu.cu](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/cuda/frequency_domain/driven_response_gpu.cu#L1649-L1650), [dense_driven_response.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/dense_driven_response.cpp#L198-L201).
  - Kontrast z testem w CI: [frequency_response.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/frequency_response.rs#L7391-L7440) (`production_rf_payload_matches_macrospin_gyromagnetic_susceptibility`).
  - Sprzeczna dokumentacja i provenance: [1000-fem-gpu-driven-response-cudss.md](file:///home/kkingstoun/git/fullmag/fullmag/docs/physics/1000-fem-gpu-driven-response-cudss.md#L43-L53) (podaje $K_{qq} + \sigma i\omega M_{qq}$ z błędnym $M_{00}=M_{11}=\alpha, M_{01}=-1, M_{10}=+1$) oraz provenance `"solve_equation":"(i omega B - L) q = f"` w [driven_response_solver.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/driven_response_solver.cpp#L7938).
- **Mechanizm i dowód:**
  Adapter w `driven_response_solver.cpp:4717-4775` błędnie zakłada w komentarzu, że legacy JVP liczy $S + i\omega M$, więc neguje oba operatory ($L = -S, B_\alpha = -M$). W efekcie `apply_Aomega_real_split` (oraz GPU Krylov, GPU cuDSS i `dense_driven_response`) rozwiązuje **$(K - i\omega M) q = +b$** zamiast $(i\omega M - K) q = +b$. Dla makrospinu ($\omega = 0$, $\mathbf{h}_{\text{rf}} = h_x\hat{\mathbf{x}}$): $+\omega_0 q_1 = -\gamma_0 h_x \implies q_1 = -h_x / H_0 < 0$ (odpowiedź diamagnetyczna przeciwna do pola!), a w rezonansie $\operatorname{Im}\chi_{xx}(\omega_0) = +M_s/(2\alpha H_0) > 0$ (błąd fazy $180^\circ$ i ujemna dyssypacja w konwencji `exp(+i omega t)`). Test w CI `production_rf_payload_matches_macrospin_gyromagnetic_susceptibility` wpisał ręcznie poprawną macierz $(i\omega M - K)$ w Rust i nigdy nie uruchomił kodu C++, dlatego defekt przeszedł niezauważony.

---

#### FD2 [KRYTYCZNY] — Operator wymiany w liniowych solverach wymuszonych to nieważony laplasjan grafowy z surowym $A_{\text{ex}}\;[\mathrm{J/m}]$ i odwrotnym znakiem
- **Lokalizacja w kodzie:**
  - [frequency_response.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/frequency_response.rs#L5183-L5272) (`build_exchange_edges`, linia `5267`: `stiffness: plan.material.exchange_stiffness`).
  - [operator_terms.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/operator_terms.cpp#L59-L99) (`out_tangent[i0] += edge.stiffness * (qi0 - ti_from_j0)`).
  - [driven_response_gpu.cu](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/cuda/frequency_domain/driven_response_gpu.cu#L541-L582) (`exchange_kernel`) i [driven_response_cudss.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/driven_response_cudss.cpp#L706-L733).
- **Mechanizm i dowód liczbowy:**
  Poprawna linearyzacja wymiany FEM P1 wymaga wkładu:
  $$\delta\mathbf{H}_{\text{ex},i} = -\frac{2}{\mu_0 M_{s,i} V_i}\sum_j \left(\int_\Omega A_{\text{ex}}\nabla N_i\cdot\nabla N_j\,dV\right)\delta\mathbf{m}_j - (\mathbf{m}_{0,i}\cdot\mathbf{H}_{\text{ex},0,i})\delta\mathbf{m}_i.$$
  Kod popełnia cztery błędy naraz:
  1. **Błąd jednostek i skali $\sim 10^{16}\text{--}10^{20}\times$:** bezpośrednio dodaje `A_ex` $[\mathrm{J/m}]$ (np. $1.3\times 10^{-11}$) do bufora pola efektywnego $[\mathrm{A/m}]$. Dla Permalloya ($A_{\text{ex}}=13\text{ pJ/m}, M_s=800\text{ kA/m}, h=5\text{ nm}$) fizyczna skala $\frac{2A_{\text{ex}}}{\mu_0 M_s h^2} \approx 1.03\times 10^9\text{ A/m}$ przewyższa wartość w kodzie o **20 rzędów wielkości** — wymiana i wszystkie mody stojące PSSW / dyspersja wymienna znikają.
  2. **Odwrotny znak:** Zeeman w [zeeman_operator.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/zeeman_operator.cpp#L69) ma znak ujemny (`-h_parallel * q`), więc przywracające pole wymiany $\delta\mathbf{H}_{\text{ex}} = -D_{\text{ex}} k^2 \delta\mathbf{m}$ musi również wchodzić ze znakiem **ujemnym** (`-s(q_i - R_{ij}q_j)`). Wszystkie 3 tory (CPU, GPU Krylov, GPU cuDSS) dodają **`+s(q_i - R_{ij}q_j)`**, co przy poprawnej skali dawałoby ujemną dyspersję $\omega(k) = \gamma_0(H_0 - D_{\text{ex}} k^2)$ i niestabilność!
  3. **Sztuczne krawędzie przez szwy periodyczne (`frequency_response.rs:5232-5256`):** wstawia krawędzie łączące duplikaty periodyczne `(node_a, node_b)`, które dla $k \neq 0$ generują niefizyczny wkład $+A_{\text{ex}}(1 - e^{\pm i\mathbf{k}\cdot\mathbf{R}})$.
  4. **Ciche ignorowanie przestrzennego `a_field` i brak członu równowagowego** $-(\mathbf{m}_0\cdot\mathbf{H}_{\text{ex}}(\mathbf{m}_0))\delta\mathbf{m}$.
  *(Dla porównania: solver modalny [poisson_airbox_shared_domain.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/operators/poisson_airbox_shared_domain.cpp#L3333-L3335) jawnie zakazuje `exchange_edges` kodem `linearization_descriptor_exchange_graph_forbidden` i asembluje prawdziwą macierz sztywności FEM P1).*

---

#### FD3 [KRYTYCZNY] — Brak członu statycznego pola równowagowego $-(\mathbf{m}_0 \cdot \mathbf{H}_{\text{eff},0})\delta\mathbf{m}$ dla anizotropii jednoosiowej, demagnetyzacji i DMI
- **Lokalizacja w kodzie:**
  - Anizotropia: [anisotropy_operator.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/anisotropy_operator.cpp#L73-L84), [driven_response_gpu.cu](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/cuda/frequency_domain/driven_response_gpu.cu#L626-L632), [driven_response_cudss.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/driven_response_cudss.cpp#L750-L767).
  - Demagnetyzacja: [api.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/api.cpp#L8088-L8095), [frequency_response.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/frequency_response.rs#L3340-L3426), [driven_response_cudss.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/driven_response_cudss.cpp#L970-L1071).
  - DMI: [mfem_dmi_operator.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/mfem_dmi_operator.cpp#L244-L305).
- **Mechanizm i błędy liczbowe:**
  Zlinearyzowany operator pola efektywnego to $\delta\mathbf{H}_{\text{eff}}(\delta\mathbf{m}) - (\mathbf{m}_0\cdot\mathbf{H}_{\text{eff},0})\delta\mathbf{m}$. Czysto-magnetyczny solver wymuszony odejmuje wyłącznie `-dot(H_ext, m0) * q` ([zeeman_operator.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/zeeman_operator.cpp#L57-L73)) i **w ogóle nie przekazuje statycznego $\mathbf{H}_{\text{eff},0}$**:
  1. **Anizotropia jednoosiowa ($K_{u1}$):** kod składa wyłącznie $+H_k (\mathbf{u}_T \mathbf{u}_T^T) q$, pomijając $-H_k (\mathbf{u}\cdot\mathbf{m}_0)^2 I\,q$. Dla namagnesowania wzdłuż osi łatwej ($\mathbf{m}_0 \parallel \mathbf{u}$, np. film PMA lub FMR wzdłuż osi łatwej) $u_1 = u_2 = 0$, więc **cała anizotropia znika ($0\text{ Hz}$ przesunięcia zamiast $\gamma_0 H_k$, błąd $10\text{--}40\text{ GHz}$)**.
  2. **Demagnetyzacja:** `apply_demag_tangent` i macierz siodłowa cuDSS liczą wyłącznie $\delta\mathbf{H}_{\text{demag}}(\delta\mathbf{m})$, bez $-(\mathbf{m}_0\cdot\mathbf{H}_{\text{demag}}(\mathbf{m}_0))\delta\mathbf{m}$:
     - **Cienka warstwa nasycona prostopadle ($\mathbf{m}_0 \parallel \hat{\mathbf{n}}$):** $\delta\mathbf{H}_{\text{demag}}(\delta\mathbf{m}) = \mathbf{0}$, podczas gdy $\mathbf{H}_{\text{demag},0} = -M_s \hat{\mathbf{n}}$. Poprawne FMR: $\omega_0 = \gamma_0(H_0 - M_s)$. Solver zwraca $\omega_0 = \gamma_0 H_0$ — dla Permalloya ($\mu_0 M_s = 1.0\text{ T}$, $B_0 = 1.5\text{ T}$) daje **$42.0\text{ GHz}$ zamiast $14.0\text{ GHz}$ (błąd $+300\%$ / $+28\text{ GHz}$)**.
     - **Kula ($N_x=N_y=N_z=1/3$):** brak kasowania $-\frac{1}{3}M_s - (-\frac{1}{3}M_s) = 0$ daje fałszywe przesunięcie $+\frac{1}{3}\gamma_0 M_s$ (**$+9.3\text{ GHz}$ błędu** dla Py).
  3. **Teksturowane stany (wiry, ściany domenowe, skyrmiony):** brak $-(\mathbf{m}_0\cdot\mathbf{H}_{\text{DMI},0})$ i $-(\mathbf{m}_0\cdot\mathbf{H}_{\text{ex},0})$ niszczy równowagę i mody Goldstone'a.

---

#### FD4 [KRYTYCZNY] — Obserwable (`susceptibility_tensor`, `absorbed_power_density`) rzutowane na moment $b$ zamiast pola $\mathbf{h}_{\text{rf}}$: błędna składowa, błąd skali $1/\gamma_0$ i zerowa absorpcja w rezonansie
- **Lokalizacja w kodzie:**
  - [driven_response_solver.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/driven_response_solver.cpp#L6707-L6846) (`build_response_point_observable_json`).
  - [accepted_artifacts.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/frequency_response/accepted_artifacts.rs#L1565-L1630) (walidator wymuszający błędne provenance).
- **Dowód matematyczny i jednostkowy:**
  Funkcja otrzymuje jako `drive_real/drive_imag` wektor momentu żyromagnetycznego $b = (+\gamma_0 h_2, -\gamma_0 h_1)\;[\mathrm{s}^{-1}]$, a nie pole $\mathbf{h}_{\text{rf}} = (h_1, h_2)\;[\mathrm{A/m}]$. Dla $\mathbf{h}_{\text{rf}} = h_x\hat{\mathbf{x}}$ ($b = (0, -\gamma_0 h_x)$):
  $$\chi_{\text{code}} = \frac{\sum M_{s,a}\,q_a b_a^*}{\sum |b_a|^2} = -\frac{1}{\gamma_0}\frac{M_s q_2}{h_x} = -\frac{1}{\gamma_0}\chi_{yx}\quad[\mathrm{A\cdot s/m}].$$
  1. **Skala zaniżona o $1/\gamma_0 \approx 4.52 \times 10^{-6}\;\mathrm{s/m}$**, mimo że provenance (i test w `accepted_artifacts.rs:1573-1579`) deklaruje `"dimensionless_si_susceptibility": true`, `"response_units": "dimensionless"`, `"response_quantity": "delta_M_over_h_drive"`.
  2. **Rzut na składową ortogonalną ($q_2$ zamiast $q_1$):** w rezonansie FMR $q_1$ jest czysto urojone (absorpcyjne), a $q_2$ czysto rzeczywiste. W konsekwencji `susceptibility_imag` i `absorbed_power_density` przyjmują kształt krzywej **dyspersyjnej** (ujemne poniżej rezonansu, **dokładnie $0$ w rezonansie**, dodatnie powyżej), a pik absorpcyjny trafia do `susceptibility_real`!
  3. **Błędny znak, brak ważenia objętością i ignorowanie `phase_convention`:** wzór `+0.5 * mu0 * omega * Im(sum(Ms * q * conj(b))) / tangent_dof_count` używa znaku `+0.5` zamiast `-0.5` dla `exp(+i omega t)`, ignoruje `phase_convention`, nie waży objętościami węzłowymi $V_a / V_{\text{mag}}$, ma błędną jednostkę $\mathrm{T\cdot s^{-2}}$ (nadmiarowy czynnik $\gamma_0$) oraz dzieli przez `2N` zamiast $N$.

---

#### FD5 [KRYTYCZNY] — Cichy fallback z wymuszonego GPU (i nieobsługiwanej fizyki) do zabawkowego diagonalnego oscylatora harmonicznego CPU
- **Lokalizacja w kodzie:**
  - [frequency_response.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/frequency_response.rs#L522-L586), [linie 2120–2161](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/frequency_response.rs#L2120-L2161), [linie 4913–4936](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/frequency_response.rs#L4913-L4936), [linie 5311–5326](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/frequency_response.rs#L5311-L5326).
- **Mechanizm:**
  Gdy `build_native_production_gpu_payload(plan)` lub `build_native_production_cpu_payload(plan)` zwróci `None` (m.in. przy $K_{u2}$, $K_{c1..3}$, przestrzennych polach anizotropii, `k_sampling = Path`, $A_{\text{ex}} \le 0$, siatce non-tet4 lub niedopasowanym `GaussianSpot.region_id`) i nie zażądano DMI, linia `2160` zwraca `Ok(None)`. Jeżeli `artifact_identity.is_none()` (standardowe wywołanie runnera), kod omija blokadę z linii `533`, wywołuje `production_cpu_frequency_response_rejection_reason` (które nie sprawdza `requested_device == Gpu` ani powyższych przyczyn `None`!) i na liniach `556-568` uruchamia **na CPU diagonalny oscylator skalarny** $(K - \omega^2 M + i\omega C)x = f$ ze sztuczną sztywnością `validation_stiffness_scale = 1.0 + 1.0 + 0.5 + 0.25`. Narusza to fundamentalny kontrakt Fullmaga („wymuszone GPU nie może mieć cichego fallbacku CPU”) oraz publikuje niefizyczny model zamiast LLG.

---

### Kategoria B — Błędy numeryczne, uwarunkowania i architektury w liniowych solverach CPU/GPU

#### FD8 [WYSOKI] — Ryzyka uwarunkowania i defekty implementacyjne w GPU cuDSS (`driven_response_cudss.cpp`) i eksporterze Poissona (`demag_poisson_sparse_export.cpp`)
- **Lokalizacja w kodzie:**
  - [driven_response_cudss.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/driven_response_cudss.cpp#L571-L576), [linie 762–774](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/driven_response_cudss.cpp#L762-L774), [linie 1004–1070](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/driven_response_cudss.cpp#L1004-L1070), [linie 1169–1315](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/driven_response_cudss.cpp#L1169-L1315), [linie 1761, 1821–1822, 1938–1951, 2130–2151](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/driven_response_cudss.cpp#L1761-L2151).
  - [demag_poisson_sparse_export.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/mfem/interactions/demag_poisson_sparse_export.cpp#L163), [linie 338–343, 394–400, 490–492](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/mfem/interactions/demag_poisson_sparse_export.cpp#L338-L492).
- **Zidentyfikowane defekty:**
  1. **Zamrożona ekwilibracja Ruiza w pojedynczym $\omega_{\text{ref}} = 2\pi\sqrt{f_{\min} f_{\max}}$:** na szerokich sweepach ($0.1\text{--}50\text{ GHz}$, rozpiętość $500\times$) i przy małym tłumieniu ($\alpha = 10^{-4}$) skalowanie traci równowagę $\mathcal{O}(1)$ (a przy zespolonym Floquet dodatkowo ignoruje znak `phase_sign` w linii `1186`). Liczba kroków iterative refinement jest zafiksowana na `CUDSS_CONFIG_IR_N_STEPS = 1` (`:1761`), a przekroczenie tolerancji przerywa cały sweep bez próby re-ekwilibracji dla bieżącego $\omega_k$.
  2. **Zepsuty eksport `ess_tdofs` i `periodic_reduced_node` dla potencjału $P_2$:** [demag_poisson_sparse_export.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/mfem/interactions/demag_poisson_sparse_export.cpp#L394-L400) mapuje `ess_tdof_list` przez tablicę P1 `ctx.mesh.periodic_reduced_node` (zamiast `periodic_potential_reduced_dof` dla P2), a linia `491` eksportuje tablicę P1 zamiast P2. Podobnie `driven_response_cudss.cpp:1938-1951` odrzuca `out_phi_stride != periodic_airbox_delta_phi_dof_count` przy P2.
  3. **Aliasing indeksów w `build_phi_reduction` (`:571-576`):** warunek `fp.node_a < n_mag && fp.node_b < n_mag` przemapowuje przez `mag_to_full` także pary węzłów z powietrza (`airbox`), jeśli ich pełne indeksy siatkowe przypadkiem są mniejsze od `n_mag`.
  4. **Niekonsekwentne `ess_tdofs` przy periodycznej redukcji $P$ (`:1004-1070`):** jeśli `ess_tdof` dzieli klasę z węzłem nie-Dirichletowskim, wiersz jednostkowy zostaje uśredniony z wierszem laplasjanu.
  5. **Węzły niemagnetyczne $M_s = 0$, nienormalizowana oś anizotropii i ryzyko `INT32_MAX`:** cuDSS odrzuca `dmi_uniform_ms <= 0` nawet przy `dmi_ms_field != nullptr`; GPU nie normalizuje `uniaxial_anisotropy_axis` (rozbieżność z CPU `anisotropy_operator.cpp:64`); eksporter pozwala na `nnz <= UINT32_MAX`, podczas gdy cuDSS otrzymuje typ ze znakiem `CUDSS_R_32I` (`INT32_MAX`).
  6. **Odpięte ścieżki:** GPU DMI (`driven_response_cudss.cpp:770-902`, `driven_response_gpu.cu:668-799`) jest zaimplementowane w CUDA, lecz zablokowane w runnerze (`frequency_response.rs:4384`); obsługa `floquet_airbox` w `driven_response_cudss.cpp:542-598` jest martwym kodem blokowanym przez dyspozytor `driven_response_solver.cpp:18163, 18272`.

---

#### FD9 [WYSOKI] — Patologie toru GPU Krylov, wyłączony prekondycjoner na otwartych brzegach i podwójny koszt Poissona w prekondycjonerze Schura
- **Lokalizacja w kodzie:**
  - [driven_response_solver.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/driven_response_solver.cpp#L2787-L2789) (wyłączenie prekondycjonera dla otwartych brzegów), [linie 6448–6587](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/driven_response_solver.cpp#L6448-L6587) (podwójny Poisson), [linie 5243–5254, 12798–12969](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/driven_response_solver.cpp#L12798-L12969) (GPU Krylov i CPU mass), [linie 1770–1839](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/driven_response_solver.cpp#L1770-L1839) (projektor Floquet).
  - [driven_response_gpu.cu](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/cuda/frequency_domain/driven_response_gpu.cu#L1524-L1628), [linie 1698–1729, 2006, 2083, 2446–2663](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/cuda/frequency_domain/driven_response_gpu.cu#L2446-L2663).
  - [frequency_response.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/frequency_response.rs#L3166-L3193).
- **Mechanizm:**
  1. **Wyłączony prekondycjoner na wszystkich otwartych brzegach (`:2787`):** `if (!request.requires_periodic_airbox_dynamic_demag) return ok;` wyłącza `block_jacobi` dla wszystkich otwartych geometrii (`Open`, `AirBoxRobin`, `AirBoxDirichlet`, `FemBem`), pozostawiając nieprekondycjonowany GMRES (stagnacja przy małym $\alpha$ i po naprawie wymiany). Dodatkowo prekondycjoner pomija DMI.
  2. **Podwójny koszt Poissona w każdej iteracji Schura (`:6500`):** wywołuje `apply_static_periodic_reduced_split_operator` (2 pełne solvy Poissona!) w każdej iteracji GMRES i każdej częstotliwości, mimo że wynik służy wyłącznie do jednorazowego `if (capture_quality)` (~50% zmarnowanego czasu CPU).
  3. **Host-orchestrated GPU Krylov przy demag:** device-resident Krylov (`driven_response_gpu.cu:2446-2663`) nie obsługuje demagu (`:12798-12801`) ani prekondycjonera, brakuje mu też detekcji stagnacji i sprawdzenia `isfinite` (oraz raportuje postęp zbiorczo dopiero po całym sweepie). Po fallbacku z cuDSS tor `production_gpu` wykonuje 2× H2D, 2× D2H i `cudaStreamSynchronize` na każdy matvec, a macierz masową `M q` liczy **na CPU** (`:5243-5254`).
  4. **Obejście strict GPU przez env (`frequency_response.rs:3166-3193`):** zmienne `FULLMAG_FEM_*GPU_DEMAG_MODE=hybrid|compat|hybrid_cpu_poisson` bez błędu przestawiają dostawcę Poissona na `"cpu"` przy `requested_device == Gpu`.
  5. **Nieidempotentny sekwencyjny projektor Floquet:** [driven_response_solver.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/driven_response_solver.cpp#L1770-L1839) i 1-wątkowy kernel `floquet_phase_project_kernel<<<1, 1>>>` ([driven_response_gpu.cu](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/cuda/frequency_domain/driven_response_gpu.cu#L2006)) uśredniają pary sekwencyjnie in-place — dla narożników 2D/3D (klasy 4/8-elementowe) rzut zależy od kolejności par i zostawia defekt fazy, w odróżnieniu od pełnego BFS w cuDSS.

---

#### FD10 [WYSOKI] — Ignorowanie `phase_convention` w `dense_driven_response` / `modal_response`, błędy matematyczne `modal_response.cpp` oraz ograniczenia P1 / `LUMPED_NODAL_LLG`
- **Lokalizacja w kodzie:**
  - [dense_driven_response.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/dense_driven_response.cpp#L198-L201), [modal_response.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/modal_response.cpp#L150-L240).
  - [operator_terms.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/operator_terms.cpp#L693-L694), [frequency_response.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/frequency_response.rs#L4286-L4379).
- **Mechanizm:**
  - Oba silniki walidacyjne (`dense_driven_response.cpp`, `modal_response.cpp`) na sztywno składają `K - i*omega*M` z $\omega > 0$, ignorując `exp_minus_i_omega_t`.
  - `modal_response.cpp:166-181` zakłada rzeczywiste, ortogonalne wektory własne ($V^T V = I$) i rzeczywiste diagonalne $K, M$, co jest **matematycznie niepoprawne** dla żyrotropowego LLG (zespolone pary sprzężone) oraz niehermitowskich układów z tłumieniem $\alpha > 0$ lub DMI (wymagających biortogonalnych lewych wektorów własnych $L^H b$). Ponadto residuum jest obliczane wyłącznie w zredukowanej bazie (maskując błąd obcięcia wysokich modów).
  - Cały liniowy tor wymuszony jest ograniczony do `fe_order == 1` i punktowej masy węzłowej (`LUMPED_NODAL_LLG`), co dla wysokich $k$ wprowadza większy błąd dyspersyjny $\mathcal{O}((kh)^2)$ niż spójna masa Galerkina.

---

### Kategoria C — Nieliniowy solver `DrivenFRC` (HBM + PALC) i stabilność `FloquetHill`

#### FD11 [KRYTYCZNY] — Ściana skalowania numerycznego na realistycznych 3D siatkach FEM (CPU i GPU)
- **Lokalizacja w kodzie:**
  - CPU `DrivenFRC`: [driven_orbit.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/nonlinear/driven_orbit.cpp#L34-L43), [linie 1113–1159](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/nonlinear/driven_orbit.cpp#L1113-L1159).
  - GPU `DrivenFRC`: [hbm_system.cuh](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_system.cuh#L36-L62), [hbm_newton.cuh](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/cuda/frequency_domain/nonlinear/hbm_newton.cuh#L76-L159), [orbit_field_linear.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/nonlinear/orbit_field_linear.cpp#L165-L168), [linie 522–617, 902–944](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/nonlinear/orbit_field_linear.cpp#L522-L617).
  - CPU & GPU `FloquetHill`: [floquet_hill.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp#L38-L43), [floquet_hill.cu](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill.cu#L34), [floquet_hill_eigensolver.cu](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill_eigensolver.cu#L19-L64).
- **Mechanizm:**
  1. **CPU `DrivenFRC`:** bezpośredni LU (`PCLU`) działa tylko do `128` niewiadomych dla siatek skończonych (przy $K=5$ to **maks. 5 spinów**, przy $K=1$ tylko **21 spinów**) i `384` dla periodycznych (maks. 27 spinów przy $K=3$). Wyżej solver włącza **nieprekondycjonowany (`PCNONE`) `KSPGMRES` + `MatMFFD` (`rtol=1e-3`)**, który stagnuje już przy 10–25 spinach ze sztywną wymianą i demagiem (co potwierdzają residua `0.26–0.29` po 160 iteracjach w [0853-fem-gpu-nonlinear-orbits-and-floquet.md](file:///home/kkingstoun/git/fullmag/fullmag/docs/physics/0853-fem-gpu-nonlinear-orbits-and-floquet.md#L1593-L1595)).
  2. **GPU `DrivenFRC`:** brak solvera Kryłowa — alokuje gęsty jakobian $(2N_{\text{spins}}(2K+1)+2)^2$, bufory `dm`/`dh` ($48 M_t N_{\text{spins}}^2$ B) i `local_jacobian` ($32 M_t N_{\text{spins}}^2$ B), rozwiązywane gęstym $O(N^3)$ `cusolverDnDgetrf`. Już przy 1000 spinów ($K=3, M_t=64$) przekracza ~12 GiB VRAM, a P2 demag buduje gęstą macierz $N_{\text{P2,free}} \times N_{\text{P2,free}}$ (limit `<= 1024` w trybie periodycznym).
  3. **CPU & GPU `FloquetHill`:** CPU ma twardy limit `D <= 512` (gęsty `EPSLAPACK` na $2D\times 2D$ — maks. 19–28 spinów); GPU używa gęstego $O(D^3)$ `cusolverDnXgeev` z limitem `256 MiB` host workspace. Brak iteracyjnego shift-invert Arnoldiego / Krylov–Schura na obu torach.

---

#### FD12 [WYSOKI] — Błędy GPU `FloquetHill` (odrzucanie modów podwojenia okresu, rozbieżność permutacji) oraz defekty kontynuacji PALC i walidacji periodycznej
- **Lokalizacja w kodzie:**
  - [floquet_hill.cu](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill.cu#L1306-L1332), [linie 1873–1920](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill.cu#L1873-L1920) vs [floquet_hill.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp#L2376-L2388), [linie 2498–2526, 2878–2916](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/nonlinear/floquet_hill.cpp#L2878-L2916).
  - [driven_branch.hpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/driven_branch.hpp#L138), [linie 220–262, 343–370](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/driven_branch.hpp#L343-L370), [driven_frc.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/driven_frc.rs#L125), [native_fem/driven_frc.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/native_fem/driven_frc.rs#L198-L213).
  - [fem_orbit_field.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp#L230-L268), [gpu/orbit_field.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/nonlinear/orbit_field.cpp#L524-L548), [floquet_stability.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/floquet_stability.rs#L142-L181).
- **Zidentyfikowane defekty:**
  1. **Fałszywe odrzucanie modów subharmonicznych / podwojenia okresu (niestabilność Suhla) na GPU `FloquetHill`:** `select_gpu_hill_mode_indices(..., forced_growth_cut = true)` obcina surowe `centered_indices` (`|<h>| <= 0.5 + 1e-8`) do `num_exponents` **przed** deduplikacją replik czasowych. Fizyczny mod podwojenia okresu ($\operatorname{Im}\mu = -\omega/2$, $\langle h \rangle = \pm 0.5$) zajmuje **dwa** sloty w cięciu, wyrzucając `num_exponents`-ty niezależny mod; po deduplikacji `unique_candidates.size() < num_exponents` wywołuje fałszywy błąd `convergence_rejected` (`:1873-1883`).
  2. **Rozbieżność permutacji i brak sortowania na CPU:** CPU zwraca wykładniki w kolejności zgrubnego pasma $K$ (`refined_matching[index].refined_index`), mogąc zwrócić nieposortowane $\operatorname{Re}(\mu)$, podczas gdy GPU jawnie ignoruje permutację (`(void)matching;`) i zwraca kolejność pasma $K+1$. Ponadto GPU po cichu filtruje niezbieżne surowe pary (`:1306-1318`) zamiast odrzucać jak CPU (`:2376-2388`), a `orbit_diagnostics_kernel<<<1u, 1u>>>` działa jednowątkowo.
  3. **Defekty kontynuacji PALC i karty Lamberta:** ciche pominięcie bracketu foldoveru, gdy punkt PALC trafi dokładnie na $\Delta\omega = 0$ (`0 * (-1) == 0` w `driven_branch.hpp:352` i `driven_frc.rs:125`); twarda 16-krokowa nieadaptacyjna rampa RF (`native_fem/driven_frc.rs:213`, sprzeczność limitu ABI `10000` vs `200`); brak detekcji bifurkacji/przełączania gałęzi; pojedyncza zamrożona karta Lamberta ($\|\mathbf{q}\| < 2$) bez re-centrowania zrywająca gałąź przy dużych kątach precesji $\theta \to \pi$.
  4. **Luki walidacji periodycznej i provenance:** ani CPU, ani GPU nie weryfikują zgodności węzłowych pól `Ms_field`, `Ku_field`, `Ku2_field`, `Kc1..3_field` wewnątrz klas periodycznych (kontrolują tylko `alpha` i `uniaxial_axis`); w `floquet_stability.rs:142-181` pełne porównanie fizyki źródła `resolved_source_fem == expected` działa tylko dla `dc || gpu_requested` (CPU 2A/2B sprawdza jedynie siatkę).

---

#### FD13 [WYSOKI] — Poważna asymetria oddziaływań CPU vs GPU w `DrivenFRC` / `FloquetHill` oraz brak niejednorodnego RF
- **Lokalizacja w kodzie:**
  - [fem_orbit_field.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp#L122-L333), [linie 768–821, 1130–1150](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/nonlinear/fem_orbit_field.cpp#L1130-L1150).
  - [gpu/orbit_field.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/nonlinear/orbit_field.cpp#L387-L424), [linie 627–637, 911–921](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/nonlinear/orbit_field.cpp#L911-L921), [orbit_field_linear.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/nonlinear/orbit_field_linear.cpp#L73-L180).
- **Mechanizm:**
  - **Brak przestrzennie niejednorodnego RF / anteny CPW / pola Oersteda** na CPU i GPU (`drive_cos/sin` są wyłącznie jednorodnymi 3-wektorami).
  - **Odrzucane na GPU (a działające na CPU):** wszystkie formy DMI (interfacial, rotated, bulk), interlayer exchange, exchange bias, interfacial anisotropy, demag Fredkin–Koehler FEM/BEM, Robin, P1 Airbox Dirichlet oraz `consistent`-mass wymiana na siatkach skończonych.
  - **Ograniczenia Blocha $Q \neq 0$ (CPU i GPU):** brak DMI, interlayer exchange, 3D periodyczności z demagiem oraz niejednorodnego $M_s$.
  - W CPU `prepare_driven_impl` brakuje jawnej blokady `interfacial_anisotropy.m_dependent_nonvariational` (obecnej w 2A i 2C).

---

### Kategoria D — Rust IR, planner, obniżenie ABI, równowaga, anteny i postprocessing FMR

#### FD14 [WYSOKI] — Ciche porzucanie oddziaływań `ProblemIR`, ignorowanie `EquilibriumSourceIR` oraz utrata `device="auto"` i fałszywe provenance CPU
- **Lokalizacja w kodzie:**
  - [crates/fullmag-plan/src/fem.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-plan/src/fem.rs#L9220-L9538) (porzucenie `mtj_interfaces`, ignorowanie `field_drives`/`solved_antenna_drives`/`frozen_spins`/`temperature`, linia `9279-9283`: utrata `auto` $\to$ `Cpu`).
  - [crates/fullmag-runner/src/fem/magnon_polaron.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fem/magnon_polaron.rs#L1006-L1041) i [crates/fullmag-runner/src/fdm/spectral.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/fdm/spectral.rs#L2327-L2441) (ignorowanie `SpatialRfProfile` i pól anizotropii).
  - [crates/fullmag-runner/src/lib.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/lib.rs#L2021-L2037), [linie 8214–8223, 8346–8394, 8507–8513](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/lib.rs#L8346-L8394).
- **Mechanizm:**
  1. **Ciche porzucanie fizyki:** `plan_fem_frequency_response` wywołuje `plan_fem_eigen_with_mechanics_proxy`, a następnie traci `eigen.mtj_interfaces`; nie sprawdza `field_drives`, `solved_antenna_drives`, `antenna_field_solve_stages`, `current_modules`, `frozen_spins` ani `problem.temperature`; `normalization` jest zapisywane do planu i nieodczytywane przez żaden solver; w sprzężonym FEM i FDM cicho ignorowany jest `SpatialRfProfile`, a w FDM dodatkowo przestrzenne `ku_field`/`kc*_field`.
  2. **Ciche ignorowanie `EquilibriumSourceIR`:** standardowy runner FEM (czysty i sprzężony) oraz sprzężony FDM w ogóle nie wykonują relaksacji dla `RelaxedInitialState` ani nie ładują pliku dla `Artifact` — używają wprost `initial_magnetization` bez sprawdzenia momentu resztkowego $\|\mathbf{m}_0 \times \mathbf{H}_{\text{eff},0}\|$ (w ścieżce `accepted` twardo `equilibrium_verified: false`).
  3. **Utrata `auto` i fałszywe provenance CPU:** `fem.rs:9279-9283` mapuje `device="auto"` na `ExecutionDevice::Cpu` (naruszając kontrakt zachowania `auto` w provenance i uniemożliwiając wybór GPU dla `auto`), a `lib.rs:8214-8513` raportuje `"fem_frequency_response_production_cpu"` / `accelerator: "cpu"` nawet dla `FemEngine::NativeGpu`.

---

#### FD15 [WYSOKI] — Detekcja pików i dopasowanie FMR, ograniczenia `FrequencyExcitationIR` i brak sprzężenia z solverem antenowym
- **Lokalizacja w kodzie:**
  - [fmr.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/eigen/artifacts/fmr.rs#L409-L433), [linie 563–688, 1194, 1397](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/eigen/artifacts/fmr.rs#L563-L688), [frequency_domain.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-api/src/router_v2/handlers/analysis/frequency_domain.rs#L2808-L2860).
  - [study.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-ir/src/study.rs#L2065-L2140), [charge_current_response.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/mfem/workflows/antenna_field_solve/charge_current_response.cpp#L111-L260), [spin_wave_response.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/spin_wave_response.rs#L174-L251), [linia 379](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/spin_wave_response.rs#L379).
- **Mechanizm:**
  1. **Piki i dopasowanie FMR:** `fmr.rs` szuka maksimów na surowym `max_response_amplitude` (łącznie z krańcami okna), stosuje wyłącznie 3-punktową parabolę bez przesunięcia współrzędnych (redukcja cyfr przy $f \sim 10^{10}\text{ Hz}$), zawsze zwraca `linewidth_hz = None` i `q_factor = None`, wpisuje błędne `"phase_convention": "exp_minus_i_omega_t"` (`:1397`, wbrew `response_block_real.rs`) i jednostkę `"A_per_m"` dla bezwymiarowego `m_complex` (`:1194`). Co więcej, produkcyjny solver FEM **nie generuje** plików `fmr/{peaks,resonance_fits,kittel_fit}.v1.json`, więc odpowiadające endpointy REST API v2 zwracają `404`.
  2. **Wymuszenie RF i anteny:** `FrequencyExcitationIR` posiada wyłącznie jeden skalar `phase_rad` (uniemożliwia polaryzację kołową/eliptyczną $\hat{\mathbf{x}} \pm i\hat{\mathbf{y}}$), a `driven_response_solver.cpp:8175` + `accepted_artifacts.rs:1462` etykietują nawet `GaussianSpot` jako `"uniform_field"`. Brak mostu między `AntennaFieldSolveStageIR` (lub `antennas.py`) a `FrequencyResponse`, a sam `charge_current_response.cpp` rozwiązuje wyłącznie statyczne przewodnictwo H1 bez efektu naskórkowego i retardacji.
  3. **`spin_wave_response.rs:379`:** przy wielu jednoczesnych `active_drives` sumuje skalarne sygnały ignorując wektory kierunku `drive.direction` (psuje polaryzację kołową) i nie wyznacza szerokości linii FWHM ani progu prominencji.

---

### Kategoria E — Control Room UI, Python DSL i bramki walidacyjne

#### FD6 [KRYTYCZNY] — Niespójność konwencji czasowych w Control Room UI: zerowanie `powerAbs` dla `exp(+iωt)` i odwrotny znak w modelu modalnym/antenowym
- **Lokalizacja w kodzie:**
  - [spectroscopyFitting.ts](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/shared/domain/analysis/spectroscopyFitting.ts#L493), [linie 552, 783, 1994–2014](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/shared/domain/analysis/spectroscopyFitting.ts#L1994-L2014).
  - [FmrSusceptibilityCard.tsx](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/analysis-resonance/components/FmrSusceptibilityCard.tsx#L94-L121).
- **Mechanizm:**
  - Linie `493`, `552` i `783` obliczają `powerAbs = Math.max(0, 2 * Math.PI * (f * 1e-9) * ci)` bez sprawdzania `time_convention`. Ponieważ dla kauzalnego `exp(+i omega t)` (publikowanego przez sprzężony FEM i FDM oraz kanoniczny kontrakt `0700`) część urojona przy absorpcji jest ujemna ($\operatorname{Im}\chi < 0$), **`Math.max(0, ...)` zeruje całą krzywą mocy pochłanianej**!
  - Z kolei `computeAntennaCouplingWeights` (`:1995-2009`) syntetyzuje podatność w przeciwnej konwencji `exp(-i omega t)` ($\operatorname{Im}\chi > 0$), przez co `FmrSusceptibilityCard` nakłada na jednym wykresie krzywe o przeciwnych znakach.

---

#### FD7 [KRYTYCZNY] — Złamany kontrakt `FrequencyResponseStageSpec.tsx` ↔ Python DSL / `ProblemIR` (nielegalne obserwable i warunki brzegowe)
- **Lokalizacja w kodzie:**
  - [FrequencyResponseStageSpec.tsx](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/inspector/inspectors/study/stages/FrequencyResponseStageSpec.tsx#L672-L678), [linie 800–811](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/inspector/inspectors/study/stages/FrequencyResponseStageSpec.tsx#L800-L811).
  - [spectralStageModels.ts](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/inspector/inspectors/study/stages/spectralStageModels.ts#L488-L500), [linia 581](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/inspector/inspectors/study/stages/spectralStageModels.ts#L581).
  - Porównanie z [outputs.py](file:///home/kkingstoun/git/fullmag/fullmag/packages/fullmag-py/src/fullmag/model/outputs.py#L16-L27), [study.py](file:///home/kkingstoun/git/fullmag/fullmag/packages/fullmag-py/src/fullmag/model/study.py#L196) oraz [frequency_response_contract.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-ir/src/frequency_response_contract.rs#L103-L113).
- **Mechanizm:**
  - Domyślna obserwabla w UI to `"spatial_average_m"`, a pozostałe opcje obejmują `"absorbed_power"` i `"port_impedance"`. Żadna z tych 3 wartości **nie istnieje** w Python `SaveResponse` ani w Rust `ResponseObservableIR` (akceptowane są m.in. `m_complex`, `susceptibility_tensor`, `absorbed_power_density`, `response_amplitude`, `response_phase`) — 3 z 4 opcji UI psują walidację i serializację IR (ponadto Python `outputs.py:19` dopuszcza `"phi_e_complex"`, którego brak w Rust).
  - `lateralBc` w UI oferuje `"periodic_1d"` i `"periodic_2d"` (brak `"periodic"` i `"floquet"`), które rzucają `ValueError` w `SUPPORTED_SPIN_WAVE_BCS`.
  - Tryb `response_map` zapisuje `k_sampling` o kształcie `{ kind: "grid", ... }`, nieobsługiwany w `direct_problem.py:3983-4000` i blokowany w `useAnalysisFrequencyData.ts:150-156`.

---

#### FD16 [WYSOKI] — Utrata `gpu_sparse_direct` w UI, złamany round-trip `script_builder`, osobliwe domyślne `damping_policy="ignore"` oraz blokada workera API
- **Lokalizacja w kodzie:**
  - [spectralStageShared.tsx](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/inspector/inspectors/study/stages/spectralStageShared.tsx#L26-L35), [FrequencyResponseStageSpec.tsx](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/inspector/inspectors/study/stages/FrequencyResponseStageSpec.tsx#L765-L774), [spectralStageModels.ts](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/inspector/inspectors/study/stages/spectralStageModels.ts#L483-L487).
  - [accepted_fem_frequency_response_worker.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-api/src/accepted_fem_frequency_response_worker.rs#L262-L324).
  - [study.py](file:///home/kkingstoun/git/fullmag/fullmag/packages/fullmag-py/src/fullmag/model/study.py#L3080-L3125), [extract_stages.py](file:///home/kkingstoun/git/fullmag/fullmag/packages/fullmag-py/src/fullmag/runtime/script_builder/extractors/extract_stages.py#L841-L906), [stages.py](file:///home/kkingstoun/git/fullmag/fullmag/packages/fullmag-py/src/fullmag/runtime/script_builder/domains/stages.py#L1691-L1768).
  - [capability-matrix-v0.md](file:///home/kkingstoun/git/fullmag/fullmag/docs/specs/capability-matrix-v0.md#L620-L621) vs [1000-fem-gpu-driven-response-cudss.md](file:///home/kkingstoun/git/fullmag/fullmag/docs/physics/1000-fem-gpu-driven-response-cudss.md#L1-L15).
- **Mechanizm:**
  1. `SUPPORTED_FREQUENCY_RESPONSE_SOLVER_METHODS` w UI zawiera 8 metod (w tym 5 niezaimplementowanych w runnerze: `cpu_sparse_direct`, `full_coupled_field_split`, `schur_reduced`, `modal_reduced`, `gpu_device_krylov`), lecz **pomija `"gpu_sparse_direct"` (cuDSS)** — istniejące projekty z cuDSS są cicho degradowane na `"auto"` (`spectralStageModels.ts:483-487`). Brak też kontrolek dla `solver_preconditioner`, `solver_rtol`, `max_iterations`, `restart_iterations` oraz `SpatialRfProfile`.
  2. Worker Control Room (`accepted_fem_frequency_response_worker.rs:262-324`) twardo odrzuca GPU, `gpu_sparse_direct`, `equilibrium="relax"` i BC periodyczne/Floqueta (akceptuje wyłącznie `fem/cpu/double/strict + Provided + Open + Auto`), mimo że `FmrSusceptibilityCard.tsx:545-549` wyświetla statyczny badge `"cuDSS Band"`.
  3. `script_builder` (`extract_stages.py`, `direct_problem.py`, `domains/stages.py`) gubi `excitation_spatial_profile`, `k_sampling`, `outputs`/`observable` oraz szereg pól `stage_override`.
  4. Python `FrequencyResponse` ma fizycznie osobliwe domyślne `damping_policy="ignore"` (biegun na osi rzeczywistej i twardy `solve_error` w cuDSS), domyślne pole `(0, 0, 1)` A/m (zerowy moment dla $\mathbf{m}_0 \parallel \hat{\mathbf{z}}$), nie odrzuca zerowego wymuszenia `(0, 0, 0)`, cicho nadpisuje `excitation_field_au_per_m` przez `excitation_field_t` i używa literówki `excitation_field_au_per_m` / `field_au_per_m` zamiast `a_per_m` (jak w `DrivenFRC`).
  5. `capability-matrix-v0.md/.json` jest nieaktualna (nadal opisuje device-resident GPU jako `explicitly gated` i nie wspomina o cuDSS) oraz sprzeczna w zapisie równania z `1000-fem-gpu-driven-response-cudss.md` i kodem.

---

#### FD17 [WYSOKI] — Wyciek obwiedni `modal_eigen` jako skalibrowanej podatności, ślepota UI na diagnostykę solvera oraz brak UI/OpenAPI dla `DrivenFRC` i `FloquetStability`
- **Lokalizacja w kodzie:**
  - [resonanceModel.ts](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/analysis-resonance/resonanceModel.ts#L1266-L1296), [linie 1395–1405](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/analysis-resonance/resonanceModel.ts#L1395-L1405).
  - [frequencyDomainChartModels.ts](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/shared/domain/analysis/frequencyDomainChartModels.ts#L1798-L1969), [useAnalysisFrequencyData.ts](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/analysis-plots/hooks/useAnalysisFrequencyData.ts#L220), [magnonicsPhysics.ts](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/shared/domain/analysis/magnonicsPhysics.ts#L471-L561).
  - [openapi_v2.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-api/src/openapi_v2.rs#L2383-L2411).
- **Mechanizm:**
  1. `resonanceModel.ts:1289` oznacza syntetyczną sumę modalną z `modal_eigen` jako `isCalibratedSusceptibility: true` (łamiąc rozdział z [0700-frequency-domain-linearized-llg.md](file:///home/kkingstoun/git/fullmag/fullmag/docs/physics/0700-frequency-domain-linearized-llg.md#L73-L95)), a linie `1395-1405` fabrykują punkty `fwhm = 2 * alpha * f` z nietłumionych modów własnych, które następnie `fitGilbertLinewidth` dzieli przez eliptyczność $\varepsilon$, wyświetlając fałszywe tłumienie $\alpha_{\text{fit}} = \alpha / \varepsilon$.
  2. W całym `apps/control-room/src/` istnieje **zero** odniesień do diagnostyki `resolved_solver_method`, `solver_fallback_reason`, `direct_solver_package`, `max_magnetic_relative_residual_l2`, `max_poisson_relative_residual_l2` ani detekcji niedopróbkowania pików ($\Delta f_{\text{step}} \gg \text{FWHM}$) czy punktów niezbieżnych (`incomplete`/`unconverged`).
  3. `buildFrequencyResponseChartModel` przełącza dominującą składową `(row, col)` tensora $3\times 3$ niezależnie w każdym punkcie częstotliwości i domyślnie nie pokazuje rozdzielonych $\chi'(f), \chi''(f)$; nakładka Kittela zakłada na sztywno nieskończoną warstwę ($N_\perp=1, N_\parallel=0$) bez ogólnych czynników odmagnesowania $(N_x, N_y, N_z)$.
  4. Brak jakiegokolwiek UI (stage spec, inspektor, wykresy foldover / mnożników Floqueta) oraz wpisów w `openapi_v2.rs:2383-2411` dla `DrivenFRC` i `FloquetStability`.

---

#### FD18 [WYSOKI] — Krytyczne luki w bramkach walidacyjnych i CI dla solverów `frequency-driven`

| Reżim / Zdolność | Istniejące testy / skrypty | Wykonywane w CI? | Status walidacji |
| :--- | :--- | :--- | :--- |
| **Liniowy makrospin (RF payload $\to \chi_{xx}$)** | [frequency_response.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/frequency_response.rs#L7391-L7440) | Tak (`bootstrap-rust.yml`) | **Unit-only (ręczne $2\times 2$ w Rust; NIE wywołuje C++/CUDA; `FD1`–`FD4` niewykryte)** |
| **Liniowy FEM CPU GMRES / GPU cuDSS** | [driven_response_contract_test.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/tests/frequency_domain/driven_response_contract_test.cpp), [driven_response_cudss_contract.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/tests/frequency_domain/driven_response_cudss_contract.cpp) | Tylko buildy FEM / ręczne GPU | **Algebra-only** (parytet cuDSS vs GMRES `5.32e-10`, ale oba tory mają te same błędy fizyczne `FD1`–`FD4`) |
| **Rust physics validation gate (`frequency_domain.rs`)** | [tests/physics_validation/frequency_domain.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/tests/physics_validation/frequency_domain.rs#L1-L52) | Tak | **0% pokrycia `driven_response`/`driven_frc`/`floquet_stability`** (wyłącznie golden snapshot dla `eigen_spectrum.v2`) |
| **Ostre rezonanse ($\alpha \le 10^{-3}$) i ogony wysokich $f$** | Brak | Nie | **NOT VERIFIED** |
| **Teksturowane stany (wir, ściana domenowa, skyrmion)** | Brak w `driven_response`, `driven_frc`, `floquet_stability` | Nie | **NOT VERIFIED** |
| **3D demag + wymiana + DMI + anizotropia (liniowy)** | Brak testu end-to-end z wyrocznią fizyczną | Nie | **NOT VERIFIED** |
| **Niezerowe $k$ (Floquet) liniowy `driven_response` z demag** | Odrzucane w plannerze ([fem.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-plan/src/fem.rs#L9567-L9582)) | Tak (planner) | **UNSUPPORTED / GATED** |
| **Przestrzenne wzbudzenie `SpatialRfProfile` / anteny** | Tylko zabawkowy 1D DCT-II w [frequency_response.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/frequency_response.rs#L8484-L8600) | Nie (brak testu MFEM) | **NOT VERIFIED (MFEM end-to-end)** |
| **Nieliniowe `DrivenFRC` (2B) bez demag + mutacje** | [driven_orbit_contract.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/tests/frequency_domain/driven_orbit_contract.cpp), [check_fem_forced_2b_oracle.py](file:///home/kkingstoun/git/fullmag/fullmag/examples/validation/check_fem_forced_2b_oracle.py) | Ręczne / bramek naukowych | **Physics-validated** (jednorodny/periodyczny, bez otwartego 3D demag) |
| **Nieliniowe `DrivenFRC` (2B) z demag** | [check_fem_forced_2b_bloch_demag.py](file:///home/kkingstoun/git/fullmag/fullmag/examples/validation/check_fem_forced_2b_bloch_demag.py) | Nie w GitHub CI | **Partial** (mała komórka periodyczna Dirichlet 30 węzłów; otwarty 3D airbox: **NOT VERIFIED**) |
| **Nieliniowe `FloquetStability` (CPU i GPU)** | [floquet_hill_contract.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/tests/frequency_domain/floquet_hill_contract.cpp), [gpu_floquet_hill_contract.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/tests/frequency_domain/gpu_floquet_hill_contract.cpp) | Ręczne / GPU gate | **Contract-verified** (brak otwartego 3D demag, brak testu subharmonicznych modów podwojenia okresu na GPU) |
| **Czysto-magnetyczny FDM `FrequencyResponse`** | [fullmag-plan/src/tests.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-plan/src/tests.rs#L16919-L16962) | Tak (planner) | **UNSUPPORTED** (poprawne odrzucenie; sprzężony magnon–polaron stanowi osobną ścieżkę) |

---

## 5. Rekomendowany plan naprawczy (P0 / P1 / P2)

### Priorytet P0 — Natychmiastowe naprawy poprawności fizycznej liniowego solvera FEM i kontraktu UI

1. **Jednolity znak równania $(i\sigma\omega M - K) q = +b \iff (K - i\sigma\omega M) q = -b$ we wszystkich torach liniowych (`FD1`):**
   - Uzgodnić znak w [driven_response_solver.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/driven_response_solver.cpp#L4717-L4775), [production_cpu_driven_response.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/production_cpu_driven_response.cpp#L600-L640), [driven_response_cudss.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/frequency_domain/driven_response_cudss.cpp#L1141-L1148), [driven_response_gpu.cu](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/cuda/frequency_domain/driven_response_gpu.cu#L1649-L1650) i [dense_driven_response.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/cpu/frequency_domain/dense_driven_response.cpp#L198-L201) (poprawić także opis równania i macierzy $M_{qq}$ w [1000-fem-gpu-driven-response-cudss.md](file:///home/kkingstoun/git/fullmag/fullmag/docs/physics/1000-fem-gpu-driven-response-cudss.md#L43-L53)).
2. **Prawdziwa macierz sztywności wymiany FEM P1 i pełne statyczne pole równowagowe $\mathbf{H}_{\text{eff},0}$ (`FD2`, `FD3`):**
   - Zastąpić graf krawędziowy `build_exchange_edges` (`stiffness = A_ex`) spójną dyskretyzacją FEM P1 $-\frac{2}{\mu_0 M_{s,i} V_i}\sum_j K_{ij}^{\text{FEM}}\delta\mathbf{m}_j$ (ze wsparciem `a_field` i `ms_field`), z właściwym ujemnym znakiem.
   - Przekazać do wszystkich liniowych operatorów C++/CUDA pełne węzłowe statyczne pole równowagowe $\mathbf{H}_{\text{eff},0} = \mathbf{H}_{\text{ext}} + \mathbf{H}_{\text{ex},0} + \mathbf{H}_{\text{ani},0} + \mathbf{H}_{\text{demag},0} + \mathbf{H}_{\text{DMI},0}$ i uwzględnić człon $-(\mathbf{m}_0 \cdot \mathbf{H}_{\text{eff},0})\delta\mathbf{m}$ (oraz $-H_k(\mathbf{u}\cdot\mathbf{m}_0)^2 I$ w `anisotropy_operator.cpp` / CUDA / cuDSS).
3. **Fizyczna projekcja obserwabli na pole $\mathbf{h}_{\text{rf}}$ z ważeniem objętościowym $V_a$ i poszanowaniem `phase_convention` (`FD4`):**
   - Przekazać oryginalny fazor pola $\mathbf{h}_{\text{rf}}\;[\mathrm{A/m}]$ (obok RHS momentu $b$) do [driven_response_solver.cpp](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/src/frequency_domain/driven_response_solver.cpp#L6707-L6846), wyznaczać pełne bezwymiarowe $\chi = \frac{\int_{V_{\text{mag}}} M_s\,\delta\mathbf{m}\cdot\mathbf{h}_{\text{rf}}^*\,dV}{\int_{V_{\text{mag}}} |\mathbf{h}_{\text{rf}}|^2\,dV}$ oraz $p_{\text{abs}} = -\frac{1}{2}\sigma_{\text{conv}}\omega\mu_0 \frac{1}{V_{\text{mag}}}\operatorname{Im}\!\int_{V_{\text{mag}}} M_s\,\delta\mathbf{m}\cdot\mathbf{h}_{\text{rf}}^*\,dV\;[\mathrm{W/m^3}]$ (z weryfikacją w `accepted_artifacts.rs`).
4. **Usunięcie cichego fallbacku GPU $\to$ zabawkowy oscylator CPU (`FD5`):**
   - W [frequency_response.rs](file:///home/kkingstoun/git/fullmag/fullmag/crates/fullmag-runner/src/frequency_response.rs#L522-L560) i `:2147-2161` wymusić twardy `Err(RunError)` zawsze, gdy `requested_device == Gpu` lub `method != DenseReference` i budowa natywnego payloadu nie powiodła się — nigdy nie uruchamiać zastępczego oscylatora diagonalnego poza jawnym `DenseReference`.
5. **Naprawa konwencji znaków i nielegalnych opcji stage speca w Control Room UI (`FD6`, `FD7`):**
   - W [spectroscopyFitting.ts](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/shared/domain/analysis/spectroscopyFitting.ts#L493-L553) uwzględnić `time_convention` (`-2π f Im(χ)` dla `exp(+iωt)`, `+2π f Im(χ)` dla `exp(-iωt)`) i ujednolicić znak w `computeAntennaCouplingWeights`.
   - W [FrequencyResponseStageSpec.tsx](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/inspector/inspectors/study/stages/FrequencyResponseStageSpec.tsx#L672-L811) i [spectralStageModels.ts](file:///home/kkingstoun/git/fullmag/fullmag/apps/control-room/src/modules/inspector/inspectors/study/stages/spectralStageModels.ts#L483-L581) poprawić legalne opcje `observable`, `lateralBc` (`periodic`, `floquet`) oraz dodać `"gpu_sparse_direct"`.

### Priorytet P1 — Stabilność numeryczna CPU/GPU, poprawki `FloquetHill`, czystość `ProblemIR` i wiarygodne dopasowanie FMR

6. **Poprawki GPU cuDSS, eksportera P2 i prekondycjonerów liniowych (`FD8`, `FD9`, `FD10`):**
   - Naprawić mapowanie P2 `ess_tdofs`/`periodic_reduced_node` w `demag_poisson_sparse_export.cpp`, usunąć aliasing indeksów w `build_phi_reduction`, dodać re-ekwilibrację Ruiza / zwiększenie `IR_N_STEPS` przy niespełnionym residuum na szerokich sweepach oraz strażnik `INT32_MAX` dla `nnz`.
   - Włączyć prekondycjoner `block_jacobi` dla otwartych brzegów (z DMI), usunąć redundantne 2× rozwiązywanie Poissona w każdej iteracji Schura (`driven_response_solver.cpp:6500`), zastąpić sekwencyjny projektor parowy Floquet pełnymi klasami BFS oraz zablokować `hybrid_cpu_poisson` dla strict GPU.
   - Odblokować zaimplementowane GPU DMI w runnerze (po naprawie `FD3`), poprawić `phase_convention` w `dense_driven_response.cpp` i zablokować używanie `modal_response.cpp` dla niehermitowskich/żyrotropowych układów bez lewych wektorów własnych.
7. **Naprawa błędów GPU `FloquetHill` i PALC (`FD12`):**
   - W [floquet_hill.cu](file:///home/kkingstoun/git/fullmag/fullmag/backends/fem/gpu/cuda/frequency_domain/nonlinear/floquet_hill.cu#L1314-L1332) deduplikować repliki $\langle h \rangle = \pm 0.5$ przed wyborem `num_exponents` (przywrócenie detekcji niestabilności podwojenia okresu), ujednolicić sortowanie wyjścia CPU vs GPU po malejącym $\operatorname{Re}(\mu)$, naprawić detekcję foldu przy $\Delta\omega = 0$ oraz dodać walidację spójności `Ms`/`Ku`/`Kc` na szwach periodycznych.
8. **Eliminacja cichych porzuceń `ProblemIR`, zachowanie `auto` i weryfikacja równowagi (`FD14`, `FD15`, `FD16`, `FD17`):**
   - Zamienić wszystkie ciche ignorowania (`mtj_interfaces`, `a_field`, `SpatialRfProfile` w sprzężonym FEM/FDM, `field_drives`, `frozen_spins`, `temperature`, `EquilibriumSourceIR::RelaxedInitialState`/`Artifact`) na jawne wykonanie lub fail-closed odrzucenie w plannerze; zachować `auto` w provenance i naprawić raportowanie `accelerator` dla FEM GPU.
   - W `fmr.rs` zastąpić 3-punktową parabolę przesuniętym dopasowaniem Lorentza (zwracającym `linewidth_hz` i `q_factor`), uzgodnić manifest `exp_plus_i_omega_t`, generować artefakty FMR również dla produkcyjnego FEM oraz wyeliminować wyciek `isCalibratedSusceptibility: true` i fabrykowanego dopasowania Gilberta z `resonanceModel.ts`.
   - Rozszerzyć worker Control Room o GPU/cuDSS/`relax`, naprawić round-trip `script_builder`, zmienić domyślne `damping_policy` w Pythonie na `"include"`, udostępnić diagnostykę solvera w UI i zaktualizować `capability-matrix-v0.md/.json`.

### Priorytet P2 — Skalowanie nieliniowego 3D FEM, polaryzacja/anteny i bramki fizyczne

9. **Prekondycjonowany solver Kryłowa dla nieliniowego `DrivenFRC` i iteracyjny eigensolver dla `FloquetHill` (`FD11`, `FD13`):**
   - Zastąpić `PCNONE` w CPU `DrivenFRC` i gęsty LU w GPU `DrivenFRC` prekondycjonowanym Newton–Krylovem (np. blokowo-diagonalnym po harmonicznych / opartym na macierzy zlinearyzowanej), wprowadzić shift-invert Krylov–Schur dla `FloquetHill` ($D > 512$), zamknąć luki parytetu GPU (DMI, P1/Robin/consistent-mass) oraz dodać re-centrowanie karty Lamberta przy dużych amplitudach.
10. **Zespolony wektor wzbudzenia RF, sprzężenie antenowe i UI dla `DrivenFRC`/`FloquetStability` (`FD15`, `FD17`):**
    - Rozszerzyć `FrequencyExcitationIR` o niezależną fazę / część zespoloną na osiach $(x, y, z)$ (polaryzacja kołowa/eliptyczna), spiąć `SolvedAntennaDrive` z `FrequencyResponse` (oraz `DrivenFRC`), dodać obsługę efektu naskórkowego i dodać pełne UI + OpenAPI dla `DrivenFRC` i `FloquetStability`.
11. **End-to-end bramki fizyczne w CI (`FD18`):**
    - Dodać do CI automatyczne testy fizyczne wywołujące prawdziwe solvery C++ (i GPU na runnerze GPU) weryfikujące: (a) znak $\operatorname{Re}\chi_{xx}(0) = +M_s/H_0 > 0$, $\operatorname{Im}\chi_{xx}(\omega_0) < 0$ i dodatnią $P_{\text{abs}}(\omega_0) > 0$, (b) dokładną częstość Kittela dla filmu w płaszczyźnie, prostopadłego ($\omega_0 = \gamma_0(H_0 - M_s)$), kuli oraz osi łatwej z $K_{u1}$, (c) falę spinową z fizycznym $A_{\text{ex}}$ i PSSW, (d) ostre rezonanse ($\alpha = 10^{-3}$) i stany teksturowane (wir/ściana domenowa), oraz (e) niestabilność podwojenia okresu w GPU `FloquetHill`.

---

## 6. Status wdrożonych poprawek (2026-12-21)

Poprawki dla wszystkich wykrytych usterek priorytetów **P0** oraz **P1** (`FD1`–`FD10`, `FD12`, `FD14`–`FD17`) zostały wdrożone w czterech etapach na gałęzi `antigravity/frequency-driven-fixes-20261221-r2` i zweryfikowane w izolowanym środowisku Docker DEV (CUDA RTX 4080 SUPER, SM 89):

| ID | Status | Commit | Kluczowe zmiany i dowody weryfikacji |
| :--- | :--- | :--- | :--- |
| **FD1** | **Naprawione** | `0334ebfd8` | Ujednolicono znak układu liniowego $(\mathrm{i}\sigma_{\text{conv}}\omega M - A)q = b$ ($M = \begin{bmatrix}1 & \alpha \\ -\alpha & 1\end{bmatrix}$) w `driven_response_solver.cpp`, `production_cpu_driven_response.cpp`, `driven_response_cudss.cpp`, `driven_response_gpu.cu` i `dense_driven_response.cpp`. Zweryfikowano fizycznym testem Kittela na CPU i GPU ($\operatorname{Re}\chi(0) = +M_s/H_0 > 0$, $\operatorname{Im}\chi(\omega_0) < 0$, $p_{\text{abs}}(\omega_0) > 0$). |
| **FD2** | **Naprawione** | `0334ebfd8`, `0759e31e7` | Wprowadzono ABI v15 (`fullmag_fem_frequency_domain_solve_driven_response_v15` + `fullmag_fem_frequency_domain_linearization_physics_v1`) oraz ścisłe wagi wymiany P1 tet4 $s_{ij} = -2\sum_{e\ni i,j} A_e V_e(\nabla N_i^{(e)}\cdot\nabla N_j^{(e)})$ ze skalowaniem $1/(\mu_0 M_s V_u)$ (wsparcie `a_field`, usunięcie duplikacji szwów periodycznych, poprawne ważenie klas periodycznych). Zweryfikowano skalowaniem częstości wymiany $1/L^2$ i testem C++/CUDA. |
| **FD3** | **Naprawione** | `0334ebfd8`, `0759e31e7` | Przekazano pełne węzłowe statyczne pole równowagowe $\mathbf{m}_0\cdot\mathbf{H}_{\text{eff},0}$ (wymiana + DMI + demag) do operatorów CPU/GPU/cuDSS oraz uzupełniono człon $-H_k(\mathbf{u}\cdot\mathbf{m}_0)^2 I$ w `anisotropy_operator.cpp`, CUDA i cuDSS. Zweryfikowano testami Kittel + anizotropia jednoosiowa na CPU i GPU. |
| **FD4** | **Naprawione** | `0334ebfd8`, `0759e31e7` | Przekazano fazor pola $\mathbf{h}_{\text{rf}}$ i objętości węzłowe $V_u$ w ABI v15; wyznaczono ważoną objętościowo, bezwymiarową podatność SI $\chi$ i fizyczną gęstość mocy $p_{\text{abs}}\;[\mathrm{W/m^3}]$ respektującą `phase_convention`; rozszerzono `accepted_artifacts.rs`. |
| **FD5** | **Naprawione** | `0759e31e7` | Usunięto cichy fallback z produkcyjnych planów FEM CPU/GPU do zabawkowego oscylatora diagonalnego — gęsty oscylator referencyjny wykonuje się wyłącznie dla jawnego `DenseReference`; niespełnienie budowy natywnego payloadu zwraca jawny błąd fail-closed. |
| **FD6** | **Naprawione** | `3a4a6221e` | W `spectroscopyFitting.ts` uzależniono znak `powerAbs` od `time_convention` / `phase_convention` (z bezpieczną inferencją znaku dla nieoznaczonych sweepów `exp(+iωt)`), dodano `timeConvention` w `computeAntennaCouplingWeights` i testy regresyjne w `spectroscopyFitting.test.ts`. |
| **FD7** | **Naprawione** | `3a4a6221e` | Zastąpiono nielegalne opcje `observable` (`spatial_average_m`, `absorbed_power`, `port_impedance`) i `lateralBc` (`periodic_1d`, `periodic_2d`) w `FrequencyResponseStageSpec.tsx` i `spectralStageModels.ts` kanonicznymi wartościami `ResponseObservableIR` (`susceptibility_tensor` domyślnie, `m_complex`, `absorbed_power_density`, `response_amplitude`, `response_phase`) oraz `periodic`/`floquet`, z bezstratną migracją przy hydracji. |
| **FD8** | **Naprawione** | `0334ebfd8` | Naprawiono P2 `ess_tdofs`/`periodic_reduced_node` w `demag_poisson_sparse_export.cpp`, usunięto aliasing indeksów w `build_phi_reduction`, ustawiono `CUDSS_CONFIG_IR_N_STEPS = 4`, dodano adaptacyjną re-ekwilibrację Ruiza przy niespełnionym residuum oraz strażnik `nnz <= INT32_MAX`. |
| **FD9** | **Naprawione** | `0334ebfd8`, `0759e31e7` | Włączono prekondycjoner `block_jacobi` dla otwartych brzegów (w tym DMI), usunięto redundantne 2× rozwiązywanie Poissona w iteracji Schura, zastąpiono sekwencyjny projektor parowy Floquet pełnymi klasami BFS, zablokowano `hybrid_cpu_poisson` dla strict GPU oraz odblokowano otwarte/$k=0$ GPU DMI (pozostawiając nonzero-$k$ Floquet GPU DMI fail-closed). |
| **FD10** | **Naprawione** | `0334ebfd8` | Naprawiono znak `phase_convention` w `dense_driven_response.cpp` i zablokowano użycie `modal_response.cpp` bez biorotogonalnych lewych wektorów własnych dla układów niehermitowskich/żyrotropowych. |
| **FD12** | **Naprawione** | `48146adeb` | W `floquet_hill.cu` przeniesiono deduplikację replik $\langle h\rangle = \pm 0.5$ przed cięcie `num_exponents` (przywracając detekcję niestabilności podwojenia okresu), ujednolicono sortowanie CPU/GPU po malejącym $\operatorname{Re}(\mu)$, naprawiono detekcję foldu PALC przy $\Delta\omega=0$, wyrównano halving kroku RF/limity ABI, dodano walidację spójności `Ms`/`Ku`/`Kc` na szwach periodycznych oraz strażnik `m_dependent_nonvariational` w CPU `DrivenFRC`. |
| **FD14** | **Naprawione** | `0759e31e7` | Zachowano `ExecutionDevice::Auto` w `crates/fullmag-plan/src/fem.rs`, naprawiono raportowanie `RuntimeEngineId::FemFrequencyResponseProductionGpu` / `"gpu"` w `capabilities.rs` i `lib.rs`, wprowadzono fail-closed odrzucanie nieobsługiwanych oddziaływań `ProblemIR` (`field_drives`, `mask_field_drives`, `current_modules`, `antenna_*`, `magnetization_constraints`, `temperature > 0`, `mtj_interfaces`), fail-closed odrzucenie niejednorodnego `SpatialRfProfile` w sprzężonych ścieżkach FEM/FDM oraz podpięto `ku1_field`/`ku2_field` w `fdm/spectral.rs`. |
| **FD15** | **Naprawione** | `0759e31e7` | W `fmr.rs` wdrożono przesunięty ($u=(f-f_p)/s$) ważony fit Lorentza wyznaczający `peak_frequency_hz`, `linewidth_hz` i `q_factor`, poprawiono `.zattrs` na `"dimensionless"` i manifest na `"exp_plus_i_omega_t"`; w `spin_wave_response.rs` wdrożono kierunkowe sumowanie wektorowe wielu napędów; dla `GaussianSpot` przekazywana jest jawna etykieta `"spatial_rf_profile"`. |
| **FD16** | **Naprawione** | `0759e31e7`, `3a4a6221e` | Dodano `"gpu_sparse_direct"` do `StudyStageAuthoringModel.ts`, `spectralStageShared.tsx` i `FrequencyResponseStageSpec.tsx`; w Pythonie odrzucono zerowe wymuszenie magnetyczne (poza `include_mechanics=True`) i jednoczesne `excitation_field_au_per_m` + `excitation_field_t`, domknięto round-trip `excitation_spatial_profile` w `extract_stages.py` / `direct_problem.py` / `domains/stages.py` oraz zaktualizowano `1000-fem-gpu-driven-response-cudss.md` i `capability-matrix-v0.md/.json`. |
| **FD17** | **Naprawione** | `3a4a6221e` | W `resonanceModel.ts` oznaczono syntetyczną krzywą antenową/analityczną jako `isCalibratedSusceptibility: false`, usunięto fabrykowanie punktów Gilberta `2*alpha*f` z modów bez `fwhmGHz` i uzależniono badge `"cuDSS Band"` w `FmrSusceptibilityCard.tsx` od rzeczywistego provenance cuDSS; w `frequencyDomainChartModels.ts` zablokowano wybór jednej stałej składowej tensora $\chi$ po całkowitej energii spektralnej; w `FrequencyResponseDiagnosticsInspectorPanel` udostępniono algorytm solvera, status fallbacku, zbieżność punktów i maksymalne residuum względne. |

### Zakres świadomie odroczony (Priorytet P2 — osobne zadania)

- **`FD11` (Skalowanie nieliniowego 3D FEM):** prekondycjonowany Newton–Krylov dla dużych 3D układów `DrivenFRC` (zastąpienie `PCNONE` na CPU i gęstego LU na GPU) oraz iteracyjny shift-invert Krylov–Schur w `FloquetHill` dla $D > 512$.
- **`FD13` (Pełny parytet oddziaływań nieliniowego GPU):** implementacja DMI, FEM/BEM, Robin, P1 Airbox Dirichlet, `consistent`-mass oraz re-centrowania karty Lamberta w nieliniowych jądrach GPU `DrivenFRC`/`FloquetHill` (obecne strażniki fail-closed chronią przed cichymi błędami).
- **`FD15`/`FD17` (Nowe funkcje produktowe P2):** niezależna zespolona polaryzacja wektorowa $(h_x, h_y, h_z) \in \mathbb{C}^3$ w `FrequencyExcitationIR`, sprzężenie `SolvedAntennaDrive` z `FrequencyResponse`/`DrivenFRC`, rozszerzenie workera API Control Room o pełne GPU/cuDSS/`relax` oraz dedykowane UI i endpointy OpenAPI v2 dla `DrivenFRC` i `FloquetStability`.
- **`FD18` (Bramki kwalifikacyjne GPU w CI):** pełna automatyzacja ciężkich bramek fizycznych GPU (stany teksturowane, ostre rezonanse $\alpha \le 10^{-3}$) na dedykowanych runnerach GPU; nowe testy fizyczne CPU/GPU dodane w tym zadaniu (Kittel, anizotropia, skalowanie wymiany $1/L^2$, podwojenie okresu GPU `FloquetHill`) są wykonywalne w suite C++/CUDA oraz `cargo test -p fullmag-runner --features fem-gpu`.
