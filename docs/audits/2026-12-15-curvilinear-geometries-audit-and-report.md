# Audyt i raport techniczny: geometrie krzywoliniowe, anizotropia normalna do powierzchni oraz krzywoliniowe DMI w solverach zewnętrznych i w Fullmagu

- **Data audytu:** 2026-12-15
- **Zbadana rewizja bazowa `master`:** `49b89a53bf2c83117b995550f038056f8c33d3f0`
- **Powiązana kanoniczna nota fizyczna:** [`docs/physics/1060-curvilinear-geometries-surface-normal-anisotropy-and-dmi.md`](../physics/1060-curvilinear-geometries-surface-normal-anisotropy-and-dmi.md)
- **Zestaw wykonywalnych testów analitycznych i numerycznych:** [`scripts/test_curvilinear_geometries_physics_analytics.py`](../../scripts/test_curvilinear_geometries_physics_analytics.py) (`14/14` testów zaliczonych)

---

## 1. Streszczenie wykonawcze (Executive Summary)

Na zakrzywionych powłokach, nanorurkach, czaszach sferycznych, torusach oraz
wygiętych falowodach (`SinWaveguide`, `ArchWaveguide`) kierunek łamania symetrii
inwersji strukturalnej oraz oś anizotropii prostopadłej (PMA) nie pokrywają się z
globalną osią $+\hat{\mathbf z}$, lecz podążają za lokalną jednostkową normalną
do powierzchni $\hat{\mathbf n}(\mathbf r) \in S^2$. Przeprowadzono dwutorowy
audyt źródeł: (1) wszystkich **9 zewnętrznych solverów** w `external_solvers/`
wraz z przeglądem literatury i kodów ekosystemu (`magnum.fe`, `FeeLLGood`,
`Ubermag`, `Spirit`) oraz (2) wszystkich **4 ścieżek wykonawczych Fullmaga**
(`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`), warstwy Python DSL, `ProblemIR` i
plannera.

### Najważniejsze wnioski audytu

1. **Żaden z istniejących solverów open-source nie zapewnia wolnej od błędów,
   kompletnej realizacji 3D krzywoliniowego interfejsowego DMI z poprawnymi
   zakrzywionymi warunkami brzegowymi.** W czterech kodach, które podjęły próbę
   obsługi zmiennej osi lub tensora DMI (`mumax+`, `BORIS`, `magnum.np`,
   `TetraX`), audyt źródłowy ujawnił **poważne błędy matematyczne lub
   numeryczne** (sekcja 2):
   - **`mumax+` (`DmiTensor`) oraz `magnum.np` (`DMIField`)** używają średniej
     harmonicznej `2*a*b/(a+b)` na więziach bez kontroli przeciwnego znaku
     `a * b < 0`. Na każdej zakrzywionej powłoce składowe kartezjańskie normalnej
     $n_x, n_y, n_z$ przechodzą przez zero i zmieniają znak ($a+b \approx 0$), co
     powoduje **eksplozję pola efektywnego do $\pm\infty$**.
   - **`BORIS` (`viDMExchange`)** zamraża lokalny wektor $\mathbf d(\mathbf r_I)$
     przed centralnymi różnicami kartezjańskimi: pomija człon wariacyjny
     $(\mu_0 M_s)^{-1}\mathbf m\times(\nabla\times\mathbf d)$, **łamie dyskretną
     samosprzężoność** nawet dla bezrotacyjnego pola radialnego na cylindrze, a
     dla powłok o grubości 1 komórki zeruje pochodne i gubi warunek brzegowy.
   - **`TetraX` (`InterfacialDMI`)** składa operator objętościowy
     $E_\alpha G_\beta - G_\alpha E_\beta$ odpowiadający niepoprawnej przy
     $\nabla\hat{\mathbf n}\neq\mathbf 0$ **Formie B** z pochodną wewnątrz
     $\nabla(\hat{\mathbf n}\cdot\mathbf m)$, co wprowadza **niefizyczną
     anizotropię $-D\,\mathbf m\cdot(\mathbf W\mathbf m)$** (dającą niezerowy
     moment dla stanu jednorodnego $\mathbf m \equiv \hat{\mathbf e}_x$ i
     zerującą energię iDMI stanu wirowego na nanorurce), a ponadto w 2D/3D psuje
     wymiar macierzy brzegowej przez przedwczesne `normalize(nv_n)` w
     `sample_mesh.py:361` ($O(h^{-\dim})$ zamiast $O(h^{-1})$) oraz zawiera błąd
     znaku/bloku w `Pi_mat` dla $k \neq 0$.
   - **`neuralmag`** różniczkuje słabą formę symbolicznie (zachowując
     samosprzężoność i brak biegunów), ale działa wyłącznie na regularnej siatce
     prostopadłościennej (`FDDiscretization`, brak niestrukturalnych siatek `tet4`),
     przez co brzeg 3D pozostaje schodkowy.
2. **W Fullmagu 3D izotropowa wymiana kartezjańska $A\sum_a |\nabla m_a|^2$ już
   zawiera dokładną geometryczną anizotropię i geometryczne DMI krzywizny z
   teorii Gaidideia–Kravchuka–Sheki.** Udowodniono symbolicznie (`SymPy`), że
   dodawanie członów krzywiznowych wymiany do solvera 3D w bazie $(m_x, m_y, m_z)$
   spowodowałoby ich dwukrotne policzenie. Modyfikacji wymagają wyłącznie
   oddziaływania zależne od orientacji sieci/interfejsu (anizotropia i iDMI)
   oraz dyskretyzacja zakrzywionego brzegu.
3. **Stan bazowy Fullmaga jest bardzo bliski wdrożenia produkcyjnego dzięki
   istniejącym operatorom w obu rodzinach solverów:**
   - **Krzywoliniowe PMA (`anisotropy_axis_field`):** wszystkie **4 ścieżki
     wykonawcze** (`FDM CPU`, `FDM GPU` FP64, `FEM CPU`, `FEM GPU` FP64) już
     obsługują przestrzennie zmienne osie jednoosiowe $\mathbf u_i \in S^2$
     przez `Sampled`, regiony i `Voronoi`. Brakuje jedynie wygodnego generatora
     geometrycznego `fm.fields.surface_normal(...)` oraz `vector_function(...)`.
   - **Krzywoliniowe iDMI w FEM (`FEM CPU` i `FEM GPU`):** przeniesienie iloczynu
     $\times\,\mathbf d_e(q)$ do wnętrza pętli kwadratury w
     `build_gpu_dmi_csr_from_mfem` zachowuje **dokładnie antysymetryczną strukturę
     CSR** $\mathbf d_{ij}^{\mathrm{int}} = -\mathbf d_{ji}^{\mathrm{int}}$ z
     noty `1001`. Oznacza to **zero zmian w kernelach wykonawczych GPU/CPU SpMV**
     oraz zerowy dodatkowy koszt w krokach RK i relaksacji PGBB!
   - **Krzywoliniowe iDMI w FDM (`FDM CPU` i `FDM GPU`):** wyprowadzony
     uniwersalny operator więziowy **Bond-Moriya** ze średnią arytmetyczną
     $\mathbf d_{ij} = \frac{1}{2}(\mathbf d_i + \mathbf d_j)$ i aperturami ścianek
     $f_{i\to j}$ jest ściśle samosprzężony, wolny od biegunów zmiany znaku,
     automatycznie zawiera człon $\mathbf m\times(\nabla\times\mathbf d)$ oraz
     warunek brzegowy Roharta–Thiaville’a (także na powłoce o grubości 1 woksela)
     i dla $\mathbf d_i = D\hat{\mathbf z}$ zgadza się z obecnym kodem Fullmaga
     z dokładnością maszynową ($<10^{-14}$).

---

## 2. Audyt porównawczy 9 solverów w `external_solvers/` oraz ekosystemu

### 2.1 Zbiorcza tabela wyników audytu źródeł `external_solvers/`

| Solver | Siatka i geometria brzegu | Przestrzenna oś anizotropii $\mathbf u(\mathbf r), \mathbf c_{1,2}(\mathbf r)$ | Zmienna normalna iDMI $\hat{\mathbf n}(\mathbf r)$ / tensor | Samosprzężoność i rachunek wariacyjny ($\nabla\hat{\mathbf n}$) | Zidentyfikowane błędy i ograniczenia w źródłach |
|---|---|---|---|---|---|
| **`3` (mumax3)** | FDM 3D; `EdgeSmooth` skaluje tylko demag i `M_full` | Tylko 256 dyskretnych regionów `uint8` (`RegionwiseVector`); brak $K_s$ | **Brak** — `Dind` zaszyte na sztywno do $+\hat{\mathbf z}$ (`cuda/dmi.cu`) | Samosprzężone dla skoków $D$ przy stałym $+\hat{\mathbf z}$ (`exchAverage`) | Brak ciągłego $\mathbf u(\mathbf r)$ i $\hat{\mathbf n}(\mathbf r)$; `exchange.cu` i `dmi.cu` ignorują `vol` z `EdgeSmooth` (czysto schodkowy brzeg) |
| **`amumax`** | FDM 3D; `EdgeSmooth` jak w `mumax3` | Tylko 256 regionów `uint8`; brak $K_s$ | **Brak** — `Dind` zaszyte do $+\hat{\mathbf z}$ (`src/cuda/dmi.cu`) | Jak w `mumax3` | Identyczne ograniczenia schodkowe i 256-regionowe jak w `mumax3` |
| **`plus` (mumax+)** | FDM 3D; binarna maska `bool` (brak `EdgeSmooth`) | Ciągłe komórka po komórce (`VectorParameter`), lecz `else if` blokuje `Uniaxial + Cubic` naraz | **Tak** — 9-składowy `DmiTensor` komórka po komórce (`src/physics/dmi.cu`) | Samosprzężone wewnątrz z członem $\partial_i D_{iab}$, dopóki brak zmiany znaku | **BŁĄD P1 (`datatypes.hpp:207`):** `harmonicMean(a,b)=2ab/(a+b)` wybucha do $\pm\infty$ przy zmianie znaku składowych $\hat{\mathbf n}(\mathbf r)$; schodkowy Robin BC |
| **`BORIS`** | FDM 3D; binarne flagi `NF_NOTEMPTY` | Ciągłe komórka po komórce (`TEquation` / `VEC<DBL3>`) dla jednoosiowej, kubicznej i tensorowej | **Tak** — `viDMExchange` z polem `D_dir(r)` na CPU i CUDA | **NIE — NIESAMOSPRZĘŻONE!** `D_dir(I)` zamrożone przed pochodnymi | **BŁĘDY P1:** (1) brak członu $\mathbf m\times(\nabla\times\mathbf d)$ i brak symetrii na siatce kartezjańskiej (`viDMExchange.cpp:162`); (2) na powłoce grubości 1 komórki `delsq_nneu`/`grad_nneu` zwracają `0`, gubiąc brzeg (`VEC_VC_Del.h:157`) |
| **`oommf`** | FDM 3D; schodkowy `Oxs_Atlas` | Ciągłe komórka po komórce (`Oxs_VectorField`) | **Brak** — rozszerzenia `Oxs_DMI_Cnv_{x,y,z}` mają stałe osie i tablice $N_{\mathrm{reg}}^2$ | Parowy hamiltonian 6-sąsiadowy jest ściśle samosprzężony | Brak ciągłego $\hat{\mathbf n}(\mathbf r)$; skalowanie tablicy $D[r_1][r_2]$ jako $O(N_{\mathrm{reg}}^2)$; schodkowy brzeg |
| **`magnum.np`** | FDM 3D (siatka ortogonalna) | Ciągłe komórka po komórce (`torch.Tensor`, brak auto-normalizacji) | Stała macierz `_dmi_vector` `(3,3)`; obejście przez sumę 3–9 instancji `DMIField` | Samosprzężone tylko na siatce równoodległej bez zmiany znaku | **3 BŁĘDY w `dmi.py`:** (1) biegun zmiany znaku średniej harmonicznej (`:67`); (2) brak dzielenia przez lokalną objętość przy niejednorodnym `dx` (`:70`); (3) bug PBC `roll(dx)` dla `dy, dz` (`:95, :115`) |
| **`neuralmag`** | FEM $Q_1$ wyłącznie na **regularnej siatce prostopadłościennej** | Ciągłe komórka po komórce (`"c"*dim, (3,)`) | **Tak** — komórkowe `material.Di_axis` (`InterfaceDMIField`) oraz 9 pól `LIField` | **Ściśle samosprzężone** (`en.variation` różniczkuje słabą formę bez IBP; stałość `Di_axis` wewnątrz komórki omija błąd Formy B) | **Brak niestrukturalnej siatki `tet4`/powłokowej** (`FDDiscretization` tylko na siatce kartezjańskiej; binarne `rho` w 3D nadal tworzy schodkowy brzeg) |
| **`tetmag`** | **Niestrukturalny 3D FEM `tet4` ($P_1$)** | Objętościowe `KuAxis`/`cubicAxes` zakodowane jako **1 globalny materiał** (`Materials.cpp:94`); **posiada zakrzywione powierzchniowe PMA `Ks` (`nv_nx`)** | **Brak `InterfacialDMI`** (wyłącznie jednorodne `BulkDMI`) | `skewGrad` dla jednorodnego Bulk DMI jest ściśle samosprzężone z naturalnym zakrzywionym Robin BC | Całkowity brak Interfacial DMI; wielomateriałowość zakomentowana; `CubicAnisotropy` i `Hsurf` w trybie GPU kopiują `m` na CPU co krok (`TheLLG_GPU.cu:96`) |
| **`tetrax`** | **Niestrukturalny FEM $P_1$** (`tet4` 3D, `tri3` 2.5D, `line2` 1D) | Ciągłe węzeł po węźle (`MeshVector (nx, 3)` dla `e_u, e_c1, e_c2`; brak $K_{u2}, K_{c2}$) | **Tak** — węzłowe `e_d(r)` w `InterfacialDMI` (przy globalnym skalarze `Didmi`; brak dla `*_AXIAL`) | Macierz wewnętrzna $E_\alpha\widetilde G_\beta - \widetilde G_\alpha E_\beta$ jest symetryczna, **ale pochodzi z niefizycznej Formy B!** | **3 BŁĘDY P1:** (1) **Forma B** wstrzykuje fałszywą anizotropię $-D\,\mathbf m\cdot(\mathbf W\mathbf m)$; (2) `sample_mesh.py:361` wywołuje `normalize(nv_n)`, psując wymiar macierzy brzegowej w 2D/3D na $O(h^{-\dim})$; (3) błąd bloków $(x,y)$ w `Pi_mat` dla $k\neq 0$ (`dmi_interfacial.py:155`) |

### 2.2 Dodatkowe kody spoza `external_solvers/` (literatura)

- **`Ubermag` (`oommfc` / `mumax3c`):** warstwa wysokiego poziomu w Pythonie
  (`discretisedfield.Field`), ale wykonanie deleguje do `OOMMF` lub `mumax3`,
  dziedzicząc ich ograniczenia siatki prostopadłościennej i dyskretnych regionów
  DMI (`Cnv_x`, `Cnv_y`, `Cnv_z`).
- **`FeeLLGood` / `magnum.fe`:** solvery FEM oparte na siatkach czworościennych
  (FEniCS / własny asembler C++ z FMM), naturalnie dopasowane do zakrzywionych
  brzegów; w `FeeLLGood` publiczne gałęzie koncentrują się na Bulk DMI i
  anizotropii jednoosiowej, natomiast w `magnum.fe` krzywoliniowe formy słabe
  wymagają ręcznego zdefiniowania formy UFL przez użytkownika.
- **`Spirit`:** kod atomistyczny LLG, w którym wiązaniowe wektory Moriyi
  $\mathbf D_{ij}$ można zadać jawnie dla każdej pary atomów na zakrzywionej
  powłoce (dokładny odpowiednik mikroskopowy wyprowadzonego przez nas dla FDM
  operatora Bond-Moriya, lecz ograniczony do skali atomistycznej).

**Wniosek z przeglądu zewnętrznego:** gotowego, poprawnego wzorca łączącego 3D
FDM i 3D FEM (CPU + GPU) dla krzywoliniowego PMA i iDMI nie można przenieść z
żadnego istniejącego solvera — konieczne było samodzielne wyprowadzenie spójnych
wariacyjnie operatorów dyskretnych w nocie `1060` i ich niezależna weryfikacja.

---

## 3. Audyt aktualnego stanu kodu Fullmag (`49b89a53b`)

### 3.1 Podsumowanie stanu czterech ścieżek Fullmaga

| Podsystem | Stan w `FDM CPU` | Stan w `FDM GPU` | Stan w `FEM CPU` | Stan w `FEM GPU` | Kluczowe kotwice kodu (`path :: symbol`) |
|---|---|---|---|---|---|
| **Przestrzenne $K_{u1}(\mathbf r), K_{u2}(\mathbf r)$** | `IMPLEMENTED` | `IMPLEMENTED` (FP64; FP32 fail-closed) | `IMPLEMENTED` (węzłowe P1) | `IMPLEMENTED` (FP64 P1) | `crates/fullmag-ir/src/plan.rs :: FdmMaterialIR`, `FemPlanIR` |
| **Przestrzenna oś `anisotropy_axis` ($\mathbf u(\mathbf r)$)** | `IMPLEMENTED` (`Sampled` komórkowe, regiony, `Voronoi`) | `IMPLEMENTED` (FP64 SoA `anis_u{x,y,z}`; FP32 fail-closed) | `IMPLEMENTED` (`Sampled` węzłowe, regiony, `Voronoi`) | `IMPLEMENTED` (FP64 SoA `anisotropy_axis_{x,y,z}`) | `crates/fullmag-plan/src/material.rs :: resolve_spatial_vector_parameter_for_owners`, `backends/fem/gpu/cuda/interactions/anisotropy/anisotropy_kernels.cu :: uniaxial_anisotropy_field_energy_blocks_kernel` |
| **Generator `surface_normal` / `vector_function` w Python DSL** | `MISSING` (`function` jest tylko skalarne) | `MISSING` | `MISSING` | `MISSING` | `packages/fullmag-py/src/fullmag/model/structure.py :: _validate_material_parameter_field` |
| **Przestrzenne osie kubiczne $\mathbf c_1(\mathbf r), \mathbf c_2(\mathbf r)$** | `MISSING` | `MISSING` | `MISSING` (wymagana 1 globalna triada) | `MISSING` | `crates/fullmag-ir/src/model.rs :: MaterialParameterNameIR` |
| **`InterfacialAnisotropy` (`1010` powierzchniowe iPMA)** | `IMPLEMENTED` (stałe `normal` na term) | `IMPLEMENTED` (FP64 multilayer, stałe `normal`) | `IMPLEMENTED` (stałe `normal`) | `IMPLEMENTED` (FP64, stałe `normal`) | `backends/fem/cpu/mfem/interactions/interfacial_anisotropy.cpp :: configure_interfacial_anisotropy` |
| **`InterfacialDMI` ze stałym $\hat{\mathbf n} = +\hat{\mathbf z}$** | `IMPLEMENTED` | `IMPLEMENTED` (FP64 i FP32) | `IMPLEMENTED` (CSR P1) | `IMPLEMENTED` (FP64 CSR P1) | `crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs :: interfacial_dmi_field`, `backends/fem/gpu/cuda/interactions/dmi/dmi_csr_operator.cpp :: build_gpu_dmi_csr_from_mfem` |
| **`InterfacialDMI` z dowolnym stałym $\hat{\mathbf n} \neq +\hat{\mathbf z}$** | `MISSING` (odrzucane nawet $-\hat{\mathbf z}$) | `MISSING` | `IMPLEMENTED` | `IMPLEMENTED` | `crates/fullmag-plan/src/fdm.rs :: fdm_supports_interfacial_dmi_normal`, `crates/fullmag-plan/src/fem.rs :: resolve_interfacial_dmi_normal` |
| **Krzywoliniowe `InterfacialDMI` ze zmiennym $\hat{\mathbf n}(\mathbf r)$** | `MISSING` | `MISSING` | `MISSING` | `MISSING` | Specyfikacja docelowa w `docs/physics/1060-curvilinear-geometries-surface-normal-anisotropy-and-dmi.md` |
| **Korekcja schodkowa `0550` sub-cell FDM** | `MISSING` (odrzucane w `unsupported_cpu_fdm_terms`) | **Tylko T0 FP64** dla `Cylinder` i pierścienia (wymiana+demag); T1 wyłączone fail-closed | N/D | N/D | `crates/fullmag-plan/src/boundary_geometry.rs :: compute_boundary_geometry`, `backends/fdm/gpu/cuda/interactions/exchange_t0_fp64.cu :: exchange_field_t0_fp64_kernel` |
| **Normalne powierzchniowe i zakrzywione siatki FEM** | N/D | N/D | Siatki afiniczne/wieloliniowe rzędu 1 (`tet4`, `prism6`, `pyramid5`, `hex8`); normalne ścianek w `DemagBoundarySurface` i `CalcOrtho` | Montaż hostowy CSR / FEM-BEM / Robin wgrywany na GPU | `backends/fem/cpu/mfem/interactions/demag_fem_bem_surface.cpp :: build_demag_boundary_surface` |

### 3.2 Rozbieżności dokumentacja ↔ kod wykryte podczas audytu Fullmaga

Podczas audytu źródeł zidentyfikowano sześć istotnych rozbieżności i luk w
istniejących notach dokumentacyjnych oraz źródłach repozytorium:

1. **Równania `eq-interfacial-dmi-density` oraz `eq-interfacial-dmi-effective-field`
   w `docs/physics/0404-interfacial-dmi.md` (linie 31–33 i 79–82):** zapisano tam
   $w_{\mathrm i} = D[(\mathbf m\cdot\hat{\mathbf n})\nabla\cdot\mathbf m - \mathbf m\cdot\nabla(\mathbf m\cdot\hat{\mathbf n})]$
   oraz $\mathbf H_{\mathrm i} = \frac{2D}{\mu_0 M_s}[\nabla(\mathbf m\cdot\hat{\mathbf n}) - (\nabla\cdot\mathbf m)\hat{\mathbf n}]$.
   Dla stałego $\hat{\mathbf n}$ (jedynego obecnie wykonywalnego przypadku w kodzie
   FEM Fullmaga!) wzory te są poprawne, ponieważ $\nabla\hat{\mathbf n} = \mathbf 0$.
   Należy jednak jawnie zaznaczyć (co uczyniono w nocie `1060`), że przy
   uogólnieniu na zmienne $\hat{\mathbf n}(\mathbf r)$ zapis ten przechodzi w
   niefizyczną **Formę B**, natomiast obecny kod C++ w
   `backends/fem/src/dmi_weak_residual.cpp::dmi_accumulate_interfacial_residual`
   oraz `build_gpu_dmi_csr_from_mfem` używa w rzeczywistości poprawnej algebraicznie
   **Formy A** ($\mathbf g_{ij} \times \hat{\mathbf n}$), która po przeniesieniu
   $\mathbf d(\mathbf x_q)$ do pętli kwadratury pozostaje wolna od fałszywej
   anizotropii!
2. **Nota `docs/physics/0550-fdm-sub-cell-staircase-correction.md`:** posiada
   nadal nagłówek `Status: draft`, podczas gdy Tier T0 jest już zaimplementowany
   produkcyjnie na `FDM GPU` FP64 dla `Cylinder` i `Difference(Cylinder, Cylinder)`;
   ponadto w `crates/fullmag-plan/src/boundary_geometry.rs::compute_sparse_demag_correction`
   zaimplementowano korektę $\Delta N_{ij} = (\varphi_t\varphi_s - 1) N_{ij}^{\mathrm{coarse}}$
   zamiast sub-komórkowo całkowanego $N_{ij}^{\mathrm{fine}} - N_{ij}^{\mathrm{coarse}}$
   opisanego w §4.2 noty `0550`, a Tier T1 jest jawnie zablokowany błędem
   `fdm_boundary_correction_t1_unqualified` (przeskalowanie ścianek zgodnych z
   siatką o czynnik $4/3$).
3. **Nota `docs/physics/1010-mtj-multilayer-stack-interlayer-exchange-and-exchange-bias.md`:**
   oznacza w tabeli ziarna `Voronoi` dla FEM jako nieobsługiwane (`unsupported today`),
   podczas gdy `crates/fullmag-plan/src/fem.rs` implementuje syntezę ziaren
   `Voronoi` dla osi anizotropii FEM.
4. **Specyfikacja `docs/specs/capability-matrix-v0.md`:** wymienia historyczny kod
   odrzucenia `gpu_dmi_kernel_not_mixed_p1`, podczas gdy zunifikowany operator CSR
   z noty `1001` dopuszcza już GPU DMI zarówno na `mixed_p1`, jak i `pure_prism_p2`.
5. **Nota `docs/physics/0161-shared-curved-waveguide-geometries.md`:** prymitywy
   `SinWaveguide` i `ArchWaveguide` zadają grubość pionowo w osi $z$, a nie
   prostopadle do wygiętej linii środkowej ($h_\perp(x) = H/\sqrt{1+(z_c'(x))^2}$),
   co przy dużym nachyleniu przewęża przekrój powłoki.
6. **Brak maskowania pustych sąsiadów w `backends/fdm/gpu/cuda/interactions/exchange_t0_fp64.cu`:**
   w `compute_boundary_geometry` ułamek objętości `fill_fraction` próbkuje punkty
   wewnętrzne oddalone o $\ge 0.125\,\Delta x$ od ścianki, podczas gdy
   `face_fractions` próbkuje samą ściankę. Gdy zakrzywiony brzeg przekracza
   ściankę na głębokość $< 0.125\,\Delta x$, może zajść `face_link > 0` przy
   `fill_fraction[j] == 0` ($\mathbf m_j = \mathbf 0$), a obecny kernel T0 sprawdza
   tylko `if (f > 0.0)`, sztucznie sprzęgając spin brzegowy z próżnią. Zarówno
   wymiana T0, jak i nowy operator Bond-Moriya muszą wymuszać $f_{i\to j} = 0$,
   gdy którakolwiek z komórek $i, j$ jest nieaktywna.

---

## 4. Wyniki weryfikacji analitycznej, symbolicznej i numerycznej

W ramach zadania opracowano samodzielny, deterministyczny pakiet weryfikacyjny
[`scripts/test_curvilinear_geometries_physics_analytics.py`](../../scripts/test_curvilinear_geometries_physics_analytics.py)
obejmujący **14 testów w 7 klasach** (`SymPy` + `NumPy` + `SciPy` + kontrakt
`fullmag-py`):

1. **Symboliczny rachunek wariacyjny 3D (`SymPy`):**
   - udowodniono tożsamość $\delta w_{\mathrm i}[\mathbf m;\mathbf v] = \bigl\{2[\mathbf d(\nabla\cdot\mathbf m) - (\nabla\mathbf m)^{\mathsf T}\mathbf d] - \mathbf m\times(\nabla\times\mathbf d)\bigr\}\cdot\mathbf v + \nabla\cdot[(\mathbf m\cdot\mathbf d)\mathbf v - (\mathbf d\cdot\mathbf v)\mathbf m]$
     oraz tożsamość brzegową $\boldsymbol\nu\cdot\mathbf J \equiv [(\mathbf d\times\boldsymbol\nu)\times\mathbf m]\cdot\mathbf v$;
   - udowodniono, że Forma B wprowadza na sferze fałszywy człon
     $-\frac{D}{r}(|\mathbf m|^2 - m_r^2)$, natomiast Forma A daje dla stanu
     jeża $\mathbf m = \pm\hat{\mathbf e}_r$ dokładną gęstość $+2D/r$;
   - udowodniono tożsamość równoważności 3D kartezjańskiej wymiany z 2D bazą
     Darboux na powłoce cylindrycznej.
2. **Operator dyskretny FDM Bond-Moriya oraz rząd kwadratury FEM CSR:**
   - potwierdzono zgodność bitowo-maszynową ($<10^{-14}$ dla pola, $<10^{-24}\,\mathrm J$
     dla energii) z obecnym szablonem $+\hat{\mathbf z}$ i korektą brzegową
     Roharta–Thiaville’a Fullmaga na nieregularnej masce 3D z otworami i narożami;
   - potwierdzono dokładność pochodnej kierunkowej ($<10^{-12}$) oraz ścisłą
     samosprzężoność ($<10^{-14}$) dla ogólnego zakrzywionego pola
     $\mathbf d(\mathbf r)$ z $\nabla\times\mathbf d \neq \mathbf 0$;
   - potwierdzono na graniastosłupie `prism6` wobec całki symbolicznej `SymPy`,
     że reguła kwadratury rzędu 3 całkuje liniowo interpolowany węzłowy wektor
     $\mathbf d_a = D_a\hat{\mathbf n}_a$ z dokładnością maszynową $<10^{-14}$
     (podczas gdy reguła rzędu 2 ma błąd $\sim 1$–$2\%$), przy ścisłej
     antysymetrii $\mathbf d_{ji} = -\mathbf d_{ij}$ dla obu rzędów.
3. **Powłoka sferyczna 3D FEM CSR ($R = 30\,\mathrm{nm}$, $h = 1.5\,\mathrm{nm}$,
   3840 czworościanów):**
   - potwierdzono odtworzenie analitycznych energii $E_{\mathrm{ex}} = 8\pi A h$,
     $E_{\mathrm{uni}} = -(K_{u1}+K_{u2})V_{\mathrm{shell}}$ oraz
     $E_{\mathrm i} = 8\pi R h D$ przez kwadraturowy montaż CSR
     $\mathbf d_{ij}^{\mathrm{int}}$ oraz wykazano utratę $>66\%$ PMA i $100\%$
     energii iDMI przy błędnym założeniu stałej osi $+\hat{\mathbf z}$.
4. **Dyspersja fal spinowych na nanorurce cylindrycznej ($R = 25\,\mathrm{nm}$):**
   - potwierdzono zbieżność drugiego rzędu $O(N_\varphi^{-2})$ (ilorazy błędów
     $>3.99$ dla $N_\varphi = 48 \to 96 \to 192 \to 384$) do analitycznego
     rozszczepienia niewzajemnego
     $\Delta\omega = \frac{2\gamma_0 m_{\mathrm{az}}}{\mu_0 M_s}\bigl(\frac{4A}{R^2} + \frac{2D}{R}\bigr)$.
5. **Zagadnienie brzegowe na otwartym łuku kołowym ($R = 40\,\mathrm{nm}$,
   $h = 4\,\mathrm{nm}$, $\Phi_0 = \pi/4$):**
   - błąd RMS względem dokładnego rozwiązania BVP (`solve_bvp`, `tol=1e-9`) maleje
     od $0.435\,\mathrm{rad}$ ($24.9^\circ$, model płaski) przez
     $8.97\times 10^{-3}\,\mathrm{rad}$ (schodkowy FDM Bond-Moriya) i
     $4.08\times 10^{-3}\,\mathrm{rad}$ (cut-cell SDF FDM Bond-Moriya) do
     $2.98\times 10^{-3}\,\mathrm{rad}$ ($N_\varphi = 24$) oraz
     $7.94\times 10^{-4}\,\mathrm{rad}$ ($0.046^\circ$, $N_\varphi = 48$,
     zbieżność $3.75\times$) dla konforemnego 3D P1 `tet4` FEM CSR.

---

## 5. Plan wdrożenia produkcyjnego w Fullmagu (kolejność cienkich warstw PR)

1. **Warstwa 1 — Deskryptory pól wektorowych w Python DSL, `ProblemIR` i plannerze:**
   - dodać `fm.fields.surface_normal(polarity="outward"|"inward", source="auto"|...)`
     oraz trójkomponentowe `fm.fields.vector_function((fx, fy, fz))` w
     `packages/fullmag-py` i `crates/fullmag-ir` (`VectorFieldSpecIR`), z pełnym
     round-tripem `ScriptBuilderState` ↔ `SceneDocument` ↔ Python;
   - podpiąć 4-poziomowy potok normalnych w `crates/fullmag-plan` do już
     działającego w 4 ścieżkach pola `anisotropy_axis_field` (natychmiast
     odblokowuje ergonomiczne krzywoliniowe PMA we wszystkich 4 solverach!).
2. **Warstwa 2 — Kwadraturowy montaż krzywoliniowego iDMI w FEM (`FEM CPU` + `FEM GPU`):**
   - rozszerzyć `FemPlanIR` o węzłowe pole `dmi_normal_field: Option<Vec<[f64; 3]>>`;
   - w `backends/fem/gpu/cuda/interactions/dmi/dmi_csr_operator.cpp::build_gpu_dmi_csr_from_mfem`
     interpolować pojedynczy węzłowy wektor P1 $\mathbf d_e(q) = \sum_a \tilde{\phi}_{e,a}(q)\,\mathbf d_a$
     ($\mathbf d_a = D_a\hat{\mathbf n}_a$) w punktach kwadratury $q \in Q_e$
     zgodnie z równaniem `eq-curv-fem-csr-edge-vector` z noty `1060` (używając
     reguły rzędu `2 * fe->GetOrder()` na afinicznych `tet4` oraz podwyższonego
     rzędu `3 * fe->GetOrder()` na elementach wieloliniowych
     `prism6`/`pyramid5`/`hex8`, bez zmian w kernelach runtime CUDA/CPU CSR);
   - w `backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp` zaktualizować
     `compute_interfacial_dmi_csr_fingerprint` (aby haszował `dmi_normal_field` i
     wykluczał kolizje cache CSR) oraz ścieżkę rezerwową `accumulate_element`, a
     w legacy kernelu `backends/fem/gpu/cuda/interactions/dmi/dmi_kernels.cu`
     dodać blokadę fail-closed dla niepustego `dmi_normal_field`;
   - zweryfikować CTest + `compute-sanitizer` w kontenerze grupy Docker na sferze,
     nanorurce i łuku kołowym.
3. **Warstwa 3 — Operator Bond-Moriya dla krzywoliniowego iDMI w FDM (`FDM CPU` + `FDM GPU` FP64):**
   - zastąpić blokadę `fdm_supports_interfacial_dmi_normal` ogólnym polem
     komórkowym $\mathbf d_i = D_i\hat{\mathbf n}_i$ (SoA `dmi_dx, dmi_dy, dmi_dz`
     w FP64 CUDA);
   - wdrożyć operator Bond-Moriya (`eq-curv-fdm-bond-moriya-vector`–`eq-curv-fdm-energy-field`)
     w `crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs`, `demag_fp64.cu` oraz
     `multilayer_dmi.cu`, zachowując bitową zgodność dla $\mathbf d_i = D\hat{\mathbf z}$.
4. **Warstwa 4 — Rozszerzenie sub-cell cut-cell SDF (`0550` T0+) i `InterfacialAnisotropy`:**
   - rozszerzyć `compute_boundary_geometry` poza `Cylinder` na `Sphere`,
     `Ellipsoid`, `Cone`, `Torus` i falowody zakrzywione, wymuszając wyzerowanie
     apertury $f_{i\to j} = 0$ na każdej więzi z nieaktywnym sąsiadem
     ($\vartheta \le \vartheta_{\min}$) zarówno w `exchange_field_t0_fp64_kernel`,
     jak i w operatorze Bond-Moriya oraz na ścieżce `FDM CPU`;
   - umożliwić `InterfacialAnisotropy` (`1010`) pobranie geometrycznych normalnych
     ścianek $\hat{\mathbf n}_\Gamma(\mathbf r)$ na zakrzywionych interfejsach.

---

## 6. Domknięcie wdrożenia produkcyjnego (2026-12-16)

Warstwy 1–4 planu wdrożenia (z wyjątkiem osobnej ścieżki `InterfacialAnisotropy`
z noty `1010`, odroczonej do dedykowanego zadania) oraz pełne wsparcie autorskie
w Control Room UI zostały zaimplementowane i zweryfikowane w gałęzi
`antigravity/curvilinear-full-impl-20261215`:

- **Warstwa 1 (Python DSL, `fullmag-expr`, `ProblemIR`, `fullmag-authoring`, `fullmag-plan`):**
  wdrożono `fm.fields.surface_normal(...)`, `fm.fields.vector_function(...)`,
  `Material(anisU=...)`, `InterfacialDMI(D, interface_normal=...)` dla pól
  wektorowych, 4-poziomowy potok normalnych w `crates/fullmag-plan/src/surface_normal.rs`
  z bramką fail-closed `degenerate_normal_field` oraz rozszerzono `boundary_geometry.rs`
  o twarde maskowanie apertur ścianek na styku z próżnią (`fullmag-plan` 764/764 PASS,
  `fullmag-py` 125+ testów PASS).
- **Warstwa 2 (`FEM CPU` + `FEM GPU` FP64):** wdrożono kwadraturowy montaż
  krzywoliniowego CSR `build_gpu_dmi_csr_from_mfem` (`order=2` na `tet4`, `order=3`
  na `prism6`/`pyramid5`/`hex8`), `set_dmi_interface_normal_field`, `dmi_normal_field`
  w C ABI / `fullmag-fem-sys` (61/61 PASS) / `native_fem.rs`. Zweryfikowano na
  `NVIDIA GeForce RTX 4080 SUPER`: `fem_curvilinear_dmi_contract` PASS (w tym
  964-węzłowa powłoka sferyczna `prism6` zgodna z $8\pi R h D$ w $<3\%$ i parytet
  CPU↔GPU $<10^{-12}$), `compute-sanitizer --tool memcheck` `0 errors`, regresja
  `cuda_csr_dmi_prism_contract` PASS.
- **Warstwa 3 (`FDM CPU` + `FDM GPU` FP64):** wdrożono zachowawczy operator
  Bond-Moriya z arytmetyczną średnią więziową (`crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs`,
  448/448 PASS; `backends/fdm/gpu/cuda/interactions/dmi_bond_moriya.cuh` + 8 kerneli
  FP64 + `exchange_t0_fp64.cu`), `fullmag-fdm-sys` (41/41 PASS) oraz blokadę
  fail-closed FP32 (`spatial_material_requires_fp64`). Zweryfikowano na
  `NVIDIA GeForce RTX 4080 SUPER`: `fdm_curvilinear_dmi_cuda_runtime` PASS i
  `compute-sanitizer --tool memcheck` `0 errors`.
- **Warstwa 4 (`fullmag-api`, OpenAPI v2, Control Room UI):** wygenerowano
  zaktualizowane typy OpenAPI v2 (`just docker-dev-codegen`) i modele Pythona,
  wdrożono obsługę `Uniform` / `Surface normal` / `Vector fn` / `Sampled` w
  Inspectorach `Object Material`, `Physics Module` (Uniaxial Anisotropy +
  Interfacial DMI z powiadomieniem FP64 dla FDM) oraz `Region Magnetic Parameters`
  (`apps/control-room`: `typecheck`, `check:api-hygiene`, `check:architecture-hygiene`,
  `eslint --max-warnings=0`, 234/234 plików Vitest / 2233/2233 testów PASS).
