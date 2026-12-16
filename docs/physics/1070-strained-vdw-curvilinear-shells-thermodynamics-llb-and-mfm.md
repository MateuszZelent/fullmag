# Zakrzywione naprężone powłoki 2D van der Waalsa: anizotropowa wymiana warstwowa, niejednorodne krzywoliniowe DMI, termodynamika przejścia Curie (Callen–Callen i LLB) oraz dual-pass MFM z PBC

- Status: `implemented` we wszystkich czterech ścieżkach (`FDM CPU`, `FDM GPU` FP64, `FEM CPU`, `FEM GPU` FP64), w Python DSL, `ProblemIR`, plannerze, OpenAPI v2 oraz Control Room UI; natywne testy kontraktowe CPU i GPU zweryfikowane na `NVIDIA GeForce RTX 4080 SUPER` z `compute-sanitizer --tool memcheck` (`0 errors`) oraz pełnym zestawem fizycznym CGT `Task 8` (`9/9`, w tym parytet `FEM GPU` FP64 vs `FEM CPU` FP64 i przełączanie igłą MFM w $293\,\mathrm{K}$); pełna wieloskalowa kwalifikacja release pozostaje oddzielną bramką
- Owners: Fullmag physics, FDM, FEM, and analysis teams
- Last updated: 2026-12-16
- Audited source revision: `7ff13eb5413ce953b8e449294e505a983ce844c2`
- Related physics notes:
  - `docs/physics/0402-uniaxial-anisotropy.md`
  - `docs/physics/0404-interfacial-dmi.md`
  - `docs/physics/0800-fem-static-pbc-demag.md`
  - `docs/physics/1060-curvilinear-geometries-surface-normal-anisotropy-and-dmi.md`
- Related audit and implementation plan:
  - `docs/audits/2026-12-16-strained-vdw-cgt-wrinkle-capability-audit.md`
  - `docs/superpowers/plans/2026-12-16-strained-vdw-curvilinear-wrinkle-implementation-plan.md`

(problem-statement)=
## 1. Problem fizyczny i motywacja

Odkrycie wzmocnionego ferromagnetyzmu aż do temperatury pokojowej ($T \le 293\,\mathrm{K}$) w silnie naprężonych fałdach i zmarszczkach warstwowego półprzewodnika van der Waalsa $\mathrm{Cr}_2\mathrm{Ge}_2\mathrm{Te}_6$ (CGT; O’Neill *et al.*, *ACS Nano* **17**, 735–742, 2023) stawia przed mikromagnetyzmem wielofizycznym problem wykraczający poza klasyczną teorię płaskich cienkich warstw o stałej temperaturze i izotropowej wymianie. W tym układzie współistnieje jednocześnie pięć silnie sprzężonych zjawisk:

1. **Zakrzywiona powłoka o stałej grubości normalnej $h$ i warunkach periodycznych (PBC).** Płatki CGT o grubości $h \in [7, 120]\,\mathrm{nm}$ (np. $h = 25\,\mathrm{nm} \approx 36$ warstw vdW przy odstępie $d_{\mathrm{vdW}} = 6.85\,\text{\AA}$) ulegają wyboczeniu w zmarszczki o wysokości $30\text{–}130\,\mathrm{nm}$. Ponieważ rozmiary płatków wynoszą kilka mikrometrów, pełne obliczenia wymagają periodycznych warunków brzegowych (1D PBC wzdłuż osi grzbietu zmarszczki lub 2D PBC dla sieci okresowych fałd) przy zachowaniu stałej grubości normalnej powłoki bez sztucznego przewężenia $h_z \cos\theta$ na zboczach.
2. **Silna anizotropia wymiany warstwowej vdW ($A_\parallel \gg A_\perp$) w układzie krzywoliniowym.** W krysztale warstwowym o grupie przestrzennej $R\bar{3}$ nadwymiana wewnątrz płaszczyzn $\mathrm{Cr\text{–}Te\text{–}Cr}$ jest znacznie silniejsza niż słabe sprzężenie międzywarstwowe van der Waalsa. Na zakrzywionej zmarszczce kierunki „w płaszczyźnie” i „prostopadły do warstw” podążają za lokalnym reperem powierzchniowym z wektorem normalnym $\hat{\mathbf n}(\mathbf r)$, co wymaga pełnego tensora wymiany $\mathbf A(\mathbf r)$ oraz 18-sąsiadowego szablonu FDM lub kwadratury FEM.
3. **Jednoczesna modulacja $D(\mathbf r)$ i $\hat{\mathbf n}(\mathbf r)$ przez odkształcenie oraz krzywiznę.** Odkształcenie rozciągające na grzbiecie ($\varepsilon \approx 1.3\%\text{–}2.3\%$) łamie lokalną symetrię inwersji i moduluje nie tylko kierunek wektora interfejsowego DMI, lecz także jego amplitudę $D(\mathbf r)$, co prowadzi do pojawienia się pełnego gradientowego pola efektywnego $\propto \mathbf m\times\nabla\times(D\hat{\mathbf n})$.
4. **Koegzystencja fazy ferromagnetycznej i paramagnetycznej w jednej strukturze przy przejściu przez $T_c^{\mathrm{bulk}} \approx 61\,\mathrm{K}$.** W temperaturze $4\,\mathrm{K}$ cały płatek (płaskie skrzydła i zmarszczka) wykazuje domeny paskowe PMA. Powyżej nieodkształconej temperatury Curie $T_c^{\mathrm{bulk}} \approx 61\,\mathrm{K}$ płaskie otoczenie staje się paramagnetyczne ($M_s \to 0$), podczas gdy odkształcony grzbiet o podwyższonym $T_c(\boldsymbol\varepsilon) \le 293\,\mathrm{K}$ pozostaje ferromagnetyczny. Wymaga to zarówno bezosobliwościowego opisu termodynamicznego na przestrzennej izotermie $T_c(\mathbf r) = T$ (skalowanie Callena–Callena z maską $M_s \ge 0$ oraz ciągłe równanie Landaua–Lifshitza–Blocha LLB), jak i odejścia od stałego $|\mathbf m|=1$.
5. **Obrazowanie dual-pass MFM po powierzchni podążającej za rzeźbą terenu oraz sprzężenie zwrotne igły.** W eksperymencie MFM sonda utrzymuje stały odstęp $\Delta z_{\mathrm{lift}} \approx 30\text{–}50\,\mathrm{nm}$ nad zakrzywioną górną powierzchnią zmarszczki (a nie nad stałą płaszczyzną $z = \mathrm{const}$), co tłumaczy niemonotoniczny wzrost kontrastu fazowego $\Delta\phi(T)$ tuż powyżej $61\,\mathrm{K}$ po zniknięciu ekranującego pola płaskich skrzydeł, a blisko $293\,\mathrm{K}$ pole rozproszone igły odwraca słabą magnetyzację grzbietu.

Niniejsza specyfikacja ustala kompletne równania rządzące, wariacyjne operatory dyskretne (FEM i FDM z PBC), kontrakty Python API / `ProblemIR`, realizację w czterech ścieżkach solvera oraz dowody walidacji dla tych pięciu podzespołów FullMaga, stanowiąc bezpośrednie rozszerzenie noty `1060-curvilinear-geometries-surface-normal-anisotropy-and-dmi.md`.

(governing-equations)=
## 2. Równania rządzące i wyprowadzenia matematyczne

### 2.1 Geometria powłoki normal-offset i kinematyka odkształceń Kirchhoffa–Love’a

Niech $\mathcal S \subset \mathbb R^3$ będzie gładką powierzchnią środkową zadaną parametryzacją Monge’a $\mathbf r_0(x, y) = (x, y, z_0(x, y))^\mathsf T$ na periodycznej lub otwartej domenie bazowej $(x, y) \in [0, L_x]\times[0, L_y]$. Styczne wektory bazy kowariantnej, pierwsza forma podstawowa (metryka) $g_{\alpha\beta}$ oraz jednostkowa normalna $\hat{\mathbf n}_0$ mają postać:

```{math}
:label: eq-vdw-shell-metric-normal
\mathbf a_\alpha = \frac{\partial \mathbf r_0}{\partial x_\alpha},
\qquad
g_{\alpha\beta} = \mathbf a_\alpha\cdot\mathbf a_\beta,
\qquad
\sqrt{g} = \sqrt{1 + (\partial_x z_0)^2 + (\partial_y z_0)^2},
\qquad
\hat{\mathbf n}_0 = \frac{\mathbf a_1 \times \mathbf a_2}{\sqrt{g}}
= \frac{(-\partial_x z_0, -\partial_y z_0, 1)^\mathsf T}{\sqrt{g}}.
```

Powłokę o stałej grubości normalnej $h > 0$ definiuje odwzorowanie normal-offset z parametrem grubościowym $\xi \in [-h/2, +h/2]$:

```{math}
:label: eq-vdw-shell-offset-map
\mathbf r(x, y, \xi) = \mathbf r_0(x, y) + \xi\,\hat{\mathbf n}_0(x, y),
\qquad
\det\mathbf J(x, y, \xi) = \sqrt{g}\left(1 - 2 H\xi + K\xi^2\right)
= \sqrt{g}(1 - \kappa_1\xi)(1 - \kappa_2\xi),
```

gdzie druga forma podstawowa $b_{\alpha\beta} = (\partial_{\alpha\beta}\mathbf r_0)\cdot\hat{\mathbf n}_0 = (\partial_{\alpha\beta} z_0)/\sqrt{g}$ definiuje operator kształtu Weingartena $S^\alpha_\beta = g^{\alpha\gamma} b_{\gamma\beta}$ o krzywiznach głównych $\kappa_{1,2}$, średniej krzywiźnie $H = \frac{1}{2}\mathrm{tr}\,\mathbf S$ oraz krzywiźnie Gaussa $K = \det\mathbf S$. Regularność geometryczna (brak samoprzecięcia ogniskowego powłoki) wymaga warunku bezosobliwościowego $\frac{h}{2}\max(|\kappa_1|,|\kappa_2|) < 1$ w każdym punkcie $\mathcal S$.

W przybliżeniu cienkiej powłoki Kirchhoffa–Love’a dla kryształu heksagonalnego/trygonalnego o swobodnej górnej powierzchni ($\sigma_{nn} = 0$) całkowity tensor odkształcenia łączy składową membranową $\varepsilon_{\alpha\beta}^{\mathrm{mem}}$, zginanie $-\xi b_{\alpha\beta}$ oraz relaksację Poissona wzdłuż osi $c$:

```{math}
:label: eq-vdw-kirchhoff-love-strain
\varepsilon_{\alpha\beta}^{\mathrm{shell}}(x, y, \xi) = \varepsilon_{\alpha\beta}^{\mathrm{mem}}(x, y) - \xi\, b_{\alpha\beta}(x, y),
\qquad
\varepsilon_{nn}^{\mathrm{shell}}(x, y, \xi) = -\frac{C_{13}}{C_{33}}\,g^{\alpha\beta}\varepsilon_{\alpha\beta}^{\mathrm{shell}}(x, y, \xi).
```

Na grzbiecie wypukłym ku górze ($\hat{\mathbf n}_0 \approx +\hat{\mathbf z}$, $\partial_{xx} z_0 < 0 \implies b_{xx} < 0$) zewnętrzna powierzchnia ($\xi = +h/2$) podlega odkształceniu rozciągającemu $\varepsilon_{ss} > 0$, zgodnemu z symulacjami powłokowymi z pracy O’Neill *et al.*

### 2.2 Krzywoliniowa anizotropowa wymiana warstwowa vdW

Niech w każdym punkcie $\mathbf r \in \Omega_m$ jednostkowa oś $c$ warstw vdW pokrywa się z lokalną normalną powierzchni $\hat{\mathbf n}(\mathbf r) \in S^2$. Izotropowa wymiana z noty `1060` ulega rozszczepieniu na sztywność w płaszczyźnie warstw $A_\parallel(\mathbf r) > 0$ oraz sztywność międzywarstwową $A_\perp(\mathbf r) \ge 0$ poprzez rzutnik $\mathbf P_\parallel(\mathbf r) = \mathbf I_3 - \hat{\mathbf n}(\mathbf r)\otimes\hat{\mathbf n}(\mathbf r)$:

```{math}
:label: eq-vdw-exchange-tensor-energy
\mathbf A(\mathbf r) = A_\parallel(\mathbf r)\left(\mathbf I_3 - \hat{\mathbf n}(\mathbf r)\otimes\hat{\mathbf n}(\mathbf r)\right) + A_\perp(\mathbf r)\,\hat{\mathbf n}(\mathbf r)\otimes\hat{\mathbf n}(\mathbf r),
\qquad
E_{\mathrm{ex}}^{\mathrm{vdW}}[\mathbf m] = \int_{\Omega_m} \sum_{c\in\{x,y,z\}} \left(\nabla m_c\right)^\mathsf T \mathbf A(\mathbf r)\,\left(\nabla m_c\right)\,\mathrm dV.
```

Pierwsza wariacja energii względem dopuszczalnej wariacji $\boldsymbol\eta$ daje formę słabą, postać silną pola efektywnego oraz jednorodny co-normalny warunek brzegowy na $\partial\Omega_m$:

```{math}
:label: eq-vdw-exchange-field-bc
\mathbf H_{\mathrm{ex}}^{\mathrm{vdW}} = \frac{2}{\mu_0 M_s(\mathbf r)}\,\nabla\cdot\!\left(\mathbf A(\mathbf r)\nabla\mathbf m\right),
\qquad
\left(\mathbf A(\mathbf r)\nabla\mathbf m\right)\boldsymbol\nu = \mathbf 0 \quad \text{na } \partial\Omega_m.
```

Ponieważ $\mathbf A(\mathbf r) = \mathbf A(\mathbf r)^\mathsf T \succeq 0$ i działa jednakowo na każdą z trzech składowych kartezjańskich $m_x, m_y, m_z$, operator ten zachowuje dokładną niezmienniczość $SO(3)$ w przestrzeni spinowej oraz zawiera geometryczne efekty krzywizny Gaidideia–Kravchuka–Sheki wzdłuż stycznych warstw vdW bez ryzyka podwójnego liczenia.

### 2.3 Niejednorodne krzywoliniowe interfejsowe DMI i prawo konstytutywne $T_c(\boldsymbol\varepsilon)$

Nadwymiana $\mathrm{Cr\text{–}Te\text{–}Cr}$ oraz asymetria wywołana gradientem zginania (efekt fleksomagnetoelektryczny / łamanie symetrii inwersji) zależą od lokalnej niezmienniczej skali odkształcenia jednoosiowego lub śladowego $\varepsilon_{\mathrm{eff}}(\mathbf r) \ge 0$. Parametryczne prawo konstytutywne wiąże lokalne odkształcenie z mikroskopową temperaturą Curie i zerotemperaturowymi parametrami bazowymi:

```{math}
:label: eq-vdw-strain-tc-constitutive
T_c(\mathbf r) = T_{c,0} + \Delta T_c\!\left(\varepsilon_{\mathrm{eff}}(\mathbf r)\right),
\qquad
\Pi_0(\mathbf r) = \Pi_0^{\mathrm{unstrained}}\left[1 + \gamma_\Pi\,\varepsilon_{\mathrm{eff}}(\mathbf r) + \eta_\Pi\,\varepsilon_{\mathrm{eff}}^2(\mathbf r)\right],
```

gdzie $\Pi_0 \in \{M_s^0, A_\parallel^0, A_\perp^0, K_{u1}^0, D^0\}$. Gdy zarówno $D(\mathbf r)$, jak i normalna powierzchni $\hat{\mathbf n}(\mathbf r)$ zmieniają się w przestrzeni, wektor interfejsowego DMI wynosi $\mathbf d(\mathbf r) = D(\mathbf r)\hat{\mathbf n}(\mathbf r)$, a energia Formy A (z noty `1060`) oraz jej pole silne przyjmują postać z pełnym członem rotacyjnym Mulkersa–krzywizny:

```{math}
:label: eq-vdw-inhomogeneous-dmi-field
\mathbf H_{\mathrm{i}}^{\mathrm{vdW}}(\mathbf r) = \frac{2}{\mu_0 M_s(\mathbf r)}\Bigl[
(\nabla\mathbf m)^{\mathsf T}\mathbf d(\mathbf r) - (\nabla\cdot\mathbf m)\,\mathbf d(\mathbf r)
\Bigr]
+ \frac{1}{\mu_0 M_s(\mathbf r)}\,\mathbf m(\mathbf r)\times\bigl(\nabla\times\mathbf d(\mathbf r)\bigr),
```

gdzie ścisła tożsamość dla części zależnej od gradientu $\mathbf d(\mathbf r) = D(\mathbf r)\hat{\mathbf n}(\mathbf r)$ brzmi:

```{math}
:label: eq-vdw-dmi-mulkers-curl
\nabla\times\mathbf d(\mathbf r) = \left(\nabla D(\mathbf r)\right)\times\hat{\mathbf n}(\mathbf r) + D(\mathbf r)\left(\nabla\times\hat{\mathbf n}(\mathbf r)\right),
\qquad
\delta E_{\mathrm i}\big|_{\text{jednorodne }\mathbf m} = 0,
\quad
E_{\mathrm i}[\mathbf m_0] = 0.
```

Na jednorodnym stanie $\mathbf m_0$ całka objętościowa momentu z członu $\nabla\times\mathbf d$ kasuje się dokładnie z brzegowym warunkiem Roharta–Thiaville’a $\mathbf d(\mathbf r)\times\boldsymbol\nu$.

### 2.4 Termodynamika przejścia ferro→paramagnetycznego (Poziom 4A i Poziom 4B LLB)

#### Poziom 4A: Skalowanie Callena–Callena, granica $\tau \to 1^-$ i maska paramagnetyczna ($M_s \ge 0$)

Dla zredukowanej lokalnej temperatury $\tau(\mathbf r) = T / T_c(\mathbf r)$ równowagowa magnetyzacja zredukowana $m_e(\tau) \in [0, 1]$ spełnia analityczne prawo Kuz’mina lub punkt stały funkcji Brillouina $m_e = B_S\!\left(\frac{3S}{S+1}\frac{m_e}{\tau}\right)$ dla $\tau < 1$ oraz $m_e = 0$ dla $\tau \ge 1$. Parametry makroskopowe skalują się wykładniczo:

```{math}
:label: eq-vdw-callen-callen-scaling
M_s(\mathbf r, T) = M_s^0(\mathbf r)\,m_e(\tau),
\qquad
A_{\parallel,\perp}(\mathbf r, T) = A_{\parallel,\perp}^0(\mathbf r)\,m_e^{\nu_A}(\tau),
\qquad
K_{u1}(\mathbf r, T) = K_{u1}^0(\mathbf r)\,m_e^{\nu_K}(\tau),
\qquad
D(\mathbf r, T) = D^0(\mathbf r)\,m_e^{\nu_D}(\tau),
```

z wykładnikami $\nu_A \approx 1.8$, $\nu_K = 3$ (Callen–Callen) oraz $\nu_D \approx 1.8$. Ponieważ $\nu_A, \nu_K, \nu_D > 1$, każde pole efektywne skaluje się dodatnio ($A/M_s \propto m_e^{\nu_A - 1} \to 0$) na izotermie krytycznej $\tau \to 1^-$, eliminując osobliwość $0/0$. Poddomena paramagnetyczna $\Omega_{\mathrm{PM}}(T) = \{\mathbf r \in \Omega_m : M_s(\mathbf r, T) = 0\}$ zostaje wyłączona z momentu dynamicznego LLG (ewentualnie zachowując indukowaną podatność liniową $\mathbf M_{\mathrm{PM}} = \chi_{\mathrm{PM}}(T)\mathbf H_{\mathrm{ext}}$ z $\chi_{\mathrm{PM}} \propto (T - T_c)^{-1}$ w solverze Poissona).

#### Poziom 4B: Bezosobliwościowe równanie Landaua–Lifshitza–Blocha (LLB) na izotermie $T_c(\mathbf r) = T$

W modelu LLB wektor $\mathbf m(\mathbf r, t) = \mathbf M(\mathbf r, t)/M_s^0(\mathbf r) \in \mathbb R^3$ nie jest ograniczony do sfery jednostkowej $S^2$. Klasyczną formę Garanina przekształcamy tożsamościowo przez rozwinięcie $\mathbf m\times(\mathbf m\times\mathbf H_{\mathrm{eff}}) = (\mathbf m\cdot\mathbf H_{\mathrm{eff}})\mathbf m - m^2\mathbf H_{\mathrm{eff}}$ ($m = \|\mathbf m\|_2$):

```{math}
:label: eq-vdw-llb-pde-decomposition
\frac{\partial \mathbf m}{\partial t} = -\gamma_0\left(\mathbf m \times \mathbf H_{\mathrm{eff}}^{\mathrm{LLB}}\right)
+ \gamma_0\alpha_\perp(\mathbf r)\,\mathbf H_{\mathrm{eff}}^{\mathrm{LLB}}
+ \gamma_0\left(\alpha_\parallel(\mathbf r) - \alpha_\perp(\mathbf r)\right)\frac{\mathbf m\cdot\mathbf H_{\mathrm{eff}}^{\mathrm{LLB}}}{m^2 + \epsilon_m^2\,\Theta(T_c - T)}\,\mathbf m,
```

gdzie $\alpha_\parallel = \frac{2\lambda}{3}\frac{T}{T_c}$, $\alpha_\perp = \lambda\left(1 - \frac{T}{3T_c}\right)$ dla $T < T_c$ oraz $\alpha_\perp \equiv \alpha_\parallel$ dla $T \ge T_c$. W rezultacie czynnik $\alpha_\parallel - \alpha_\perp$ znika **tożsamościowo** powyżej i dokładnie na $T = T_c(\mathbf r)$, znosząc osobliwość $1/m^2$ przy $\mathbf m = \mathbf 0$ bez jakiegokolwiek sztucznego obcinania.

Aby usunąć klasyczne osobliwości $1/(T - T_c(\mathbf r))$ na przestrzennej izotermie $T_c(\mathbf r) = T$ obecne w wielomianowych wzorach Garanina, podłużne pole przywracające formułujemy z dokładnego potencjału molekularnego Brillouina–Landaua dla spinu $S$ ($S = 3/2$ dla $\mathrm{Cr}^{3+}$) i momentu atomowego $\mu_{\mathrm{at}} = g\mu_{\mathrm B} S$:

```{math}
:label: eq-vdw-llb-brillouin-field
\mathbf H_\parallel(\mathbf m, T, T_c(\mathbf r)) = \frac{k_{\mathrm B}}{\mu_0\,\mu_{\mathrm{at}}}
\left[T_c(\mathbf r) - \frac{S+1}{3S}\,T\,\frac{B_S^{-1}(m)}{m}\right]\mathbf m,
\qquad
\lim_{m\to 0} \frac{B_S^{-1}(m)}{m} = \frac{3S}{S+1} + \frac{9 S (2S^2 + 2S + 1)}{10(S+1)^3} m^2,
```

co wynika dokładnie z odwrócenia rozwinięcia $B_S(y) = \frac{S+1}{3S}y - \frac{(S+1)(2S^2+2S+1)}{90 S^3}y^3 + O(y^5)$, daje gładką ($C^\infty$) w punkcie $T = T_c(\mathbf r)$ liniową podatność Curie–Weissa $\chi_\parallel = \frac{\mu_0 M_s^0 \mu_{\mathrm{at}}}{k_{\mathrm B}(T - T_c)}$ dla $T > T_c$ oraz dokładnie odtwarza równowagę $m_e = B_S\!\left(\frac{3S}{S+1}\frac{T_c}{T}m_e\right)$ poniżej $T_c$.

W produkcyjnej realizacji FP64 (współdzielonej w `backends/fem/core/llb_math.hpp`, `crates/fullmag-engine/src/fdm/cpu/llb.rs` i `backends/fdm/gpu/cuda/integrators/llb_heun_fp64.cu`) stabilność numeryczną w całym zakresie temperatur $T \in [0, 2 T_c]$ zapewniają dwa ścisłe zabezpieczenia:
- **Bezkasacyjna seria Maclaurina–Bernoulliego 12. rzędu** dla $B_S(y)$ oraz $B_S'(y)$ w obszarze $a y < 0.2$ (gdzie $a = \frac{2S+1}{2S}, b = \frac{1}{2S}$), znosząca analitycznie bieguny $1/y$ i $1/y^2$ na styku z szeregiem Taylora przy $m = 10^{-4}$ (ciągłość $< 10^{-11}$, zgodność z dokładnym $\operatorname{atanh}(m)/m$ dla $S = 1/2$ poniżej $10^{-12}$), wraz z bezprzepełnieniową postacią $\coth(z) = (1 + e^{-2z})/(1 - e^{-2z})$ dla $z \ge 1$ i stabilnym obliczaniem $1 - B_S(y)$ dla $b y \ge 1$.
- **Głębokokriogeniczna ściana nasycenia ($T \ll T_c$, np. $4\,\mathrm{K}$ przy $T_c \in [126, 331]\,\mathrm{K}$):** gdy $1 - m_e < \epsilon_{\mathrm{mach}}$ w FP64, obcięcie argumentu na $m_{\mathrm{cap}} = 1 - 10^{-9}$ może spełniać $\frac{S+1}{3S} T \frac{B_S^{-1}(m_{\mathrm{cap}})}{m_{\mathrm{cap}}} < T_c$. Dla $m > m_{\mathrm{cap}}$ przedłużamy współczynnik przywracający gładką liniową ścianą $C_\parallel = \frac{k_{\mathrm B}}{\mu_0 \mu_{\mathrm{at}}}\!\left[T_c - \max\!\left(\frac{S+1}{3S} T \frac{B_S^{-1}(m_{\mathrm{cap}})}{m_{\mathrm{cap}}}, T_c\right) - \frac{T_c}{0.01}(m - m_{\mathrm{cap}})\right]$, utrzymując $|\mathbf m|$ ograniczone w pobliżu $1$ w $4\,\mathrm{K}$ bez jakiejkolwiek modyfikacji dokładnego obszaru $m \le m_{\mathrm{cap}}$ (w tym izotermy $T = T_c$ i prawa Curie–Weissa).

W obecności fluktuacji termicznych FDT do równania LLB wchodzą niezależne białe szumy gaussowskie: addytywne pole poprzeczne $\mathbf H_{\mathrm{th},\perp}$ o wariancji proporcjonalnej do $(\alpha_\perp - \alpha_\parallel)$ oraz dryf/fluktuacja podłużna $\boldsymbol\zeta_\parallel$:

```{math}
:label: eq-vdw-llb-stochastic-fdt
\left\langle \zeta_{\parallel,a}(\mathbf r, t)\,\zeta_{\parallel,b}(\mathbf r', t') \right\rangle
= \frac{2\gamma_0 \alpha_\parallel k_{\mathrm B} T}{\mu_0 M_s^0 V_i}\,\delta_{ab}\delta(\mathbf r - \mathbf r')\delta(t - t'),
\qquad
\left\langle H_{\mathrm{th},\perp,a}\,H_{\mathrm{th},\perp,b} \right\rangle
= \frac{2 k_{\mathrm B} T}{\gamma_0 \mu_0 M_s^0 V_i}\frac{\alpha_\perp - \alpha_\parallel}{\alpha_\perp^2}\Theta(T_c - T)\,\delta_{ab}\delta_{tt'},
```

skąd dla $T \ge T_c(\mathbf r)$ natychmiast $\boldsymbol\zeta_\perp \equiv \mathbf 0$, co zachowuje izotropową równowagę paramagnetyczną w stanie $\mathbf m = \mathbf 0$.

### 2.5 Dual-pass MFM po powierzchni zakrzywionej z PBC oraz pole zwrotne igły

Sonda MFM porusza się na stałej wysokości roboczej $\Delta z_{\mathrm{lift}}$ nad górną powierzchnią powłoki $\mathbf r_{\mathrm{top}}(x,y) = \mathbf r_0(x,y) + \frac{h}{2}\hat{\mathbf n}_0(x,y)$, tj. po zakrzywionej powierzchni skanowania $\mathbf r_{\mathrm{scan}}(x, y) = (x, y, z_{\mathrm{top}}(x, y) + \Delta z_{\mathrm{lift}})^\mathsf T$. Przesunięcie fazy oscylacji wspornika wyraża się poprzez drugą pochodną energii oddziaływania igły z polem rozproszonym próbki $\mathbf H_{\mathrm{stray}} = -\nabla\phi_{\mathrm{demag}}$ (z okresowymi replikami PBC po osiach $x, y$):

```{math}
:label: eq-vdw-mfm-phase-signal
\Delta\phi_{\mathrm{MFM}}(\mathbf r_{\mathrm{scan}}) = -\frac{Q_{\mathrm c}}{k_{\mathrm c}}\,\frac{\partial F_z}{\partial z}(\mathbf r_{\mathrm{scan}})
= -\frac{Q_{\mathrm c}\,\mu_0}{k_{\mathrm c}}\left[
q_{\mathrm{tip}}\,\frac{\partial H_{\mathrm{stray},z}}{\partial z}(\mathbf r_{\mathrm{scan}})
+ m_{\mathrm{tip},z}\,\frac{\partial^2 H_{\mathrm{stray},z}}{\partial z^2}(\mathbf r_{\mathrm{scan}})
\right],
```

gdzie dla jądra dipolowego o wektorze przesunięcia $\mathbf R = \mathbf r_{\mathrm{scan}} - \mathbf r_j + \mathbf L_{n_x, n_y}$, odległości $r = \|\mathbf R\|_2$ i rzucie $\alpha_j = \boldsymbol\mu_j\cdot\mathbf R$ ($\boldsymbol\mu_j = M_s^0\mathbf m_j V_j$) dokładne analityczne pochodne względem $z_{\mathrm{scan}}$ (ponieważ $\partial/\partial z_{\mathrm{scan}} \equiv \partial/\partial R_z$) oraz wzajemne pole zwrotne igły w próbce wynoszą:

```{math}
:label: eq-vdw-mfm-kernel-and-tip
\frac{\partial^2 H_{\mathrm{stray},z}}{\partial z^2} = \frac{1}{4\pi}\sum_{j, n_x, n_y}\left[
\frac{9\mu_{j,z}}{r^5} - \frac{15(3\mu_{j,z} R_z^2 + 3\alpha_j R_z)}{r^7} + \frac{105\alpha_j R_z^3}{r^9}
\right],
\qquad
\mathbf H_{\mathrm{tip}}(\mathbf r; \mathbf r_{\mathrm{tip}}) = \frac{1}{4\pi}\left[
\frac{q_{\mathrm{tip}}\mathbf R'}{r'^3} + \frac{3(\mathbf m_{\mathrm{tip}}\cdot\mathbf R')\mathbf R'}{r'^5} - \frac{\mathbf m_{\mathrm{tip}}}{r'^3}
\right],
```

gdzie $\mathbf R' = \mathbf r - \mathbf r_{\mathrm{tip}}$ ($r' = \|\mathbf R'\|_2$). Implementacja w `packages/fullmag-py/src/fullmag/analysis/mfm.py` oraz `crates/fullmag-api/src/analysis/mfm_lift_scan.rs` uogólnia również drugi człon na dowolnie pochylony dipol igły $\mathbf m_{\mathrm{tip}}\cdot\partial_z^2\mathbf H_{\mathrm{stray}}$ oraz piramidalne sondy monopolowo-dipolowe CoCr $(q_{\mathrm{tip}}, \mathbf m_{\mathrm{tip}})$. Postać analityczna eliminuje błąd różnic skończonych oraz daje niemonotoniczne maksimum kontrastu $\Delta\phi_{\mathrm{pp}}(T)$ powyżej $T_c^{\mathrm{bulk}} = 61\,\mathrm{K}$, gdy zanik ferromagnetycznego tła skrzydeł znosi ekranowanie strumienia wokół grzbietu zmarszczki, a człon $\mathbf H_{\mathrm{tip}}$ (`DipolarTipField`) pozwala bezpośrednio zasymulować odwracanie polaryzacji słabej zmarszczki przez igłę w $293\,\mathrm{K}$.

(symbols-and-si-units)=
## 3. Symbole i jednostki SI

| Symbol | Znaczenie fizyczne | Jednostka SI |
|---|---|---:|
| $\mathbf r_0(x, y)$ | wektor położenia punktu powierzchni środkowej powłoki | $\mathrm{m}$ |
| $\xi$ | współrzędna grubościowa normal-offset powłoki ($\xi \in [-h/2, +h/2]$) | $\mathrm{m}$ |
| $h$ | stała grubość normalna powłoki vdW | $\mathrm{m}$ |
| $g_{\alpha\beta}, \sqrt{g}$ | tensor metryczny i pierwiastek wyznacznika metryki powierzchni środkowej | $1$ |
| $\hat{\mathbf n}_0, \hat{\mathbf n}(\mathbf r)$ | jednostkowa normalna do powierzchni środkowej / warstw vdW | $1$ |
| $b_{\alpha\beta}, S^\alpha_\beta$ | druga forma podstawowa i tensor krzywizny Weingartena | $\mathrm{m^{-1}}$ |
| $H, K, \kappa_1, \kappa_2$ | krzywizna średnia, krzywizna Gaussa oraz krzywizny główne | $\mathrm{m^{-1}}, \mathrm{m^{-2}}$ |
| $\mathbf J$ | macierz Jacobiego odwzorowania normal-offset powłoki 3D | $1$ |
| $\varepsilon_{\alpha\beta}^{\mathrm{shell}}, \varepsilon_{\mathrm{eff}}$ | składowe tensora odkształcenia Kirchhoffa–Love’a i odkształcenie efektywne | $1$ |
| $C_{13}, C_{33}$ | składowe heksagonalnego tensora sztywności sprężystej | $\mathrm{Pa}$ |
| $\mathbf A(\mathbf r), A_\parallel, A_\perp$ | tensor wymiany vdW oraz sztywności w płaszczyźnie i między warstwami | $\mathrm{J\,m^{-1}}$ |
| $\mathbf m(\mathbf r, t)$ | wektor zredukowanej magnetyzacji (w LLG na $S^2$, w LLB w $\mathbb R^3$) | $1$ |
| $E_{\mathrm{ex}}^{\mathrm{vdW}}, \mathbf H_{\mathrm{ex}}^{\mathrm{vdW}}$ | energia i pole efektywne anizotropowej wymiany warstwowej vdW | $\mathrm{J}, \mathrm{A\,m^{-1}}$ |
| $\mu_0$ | przenikalność magnetyczna próżni | $\mathrm{N\,A^{-2}}$ |
| $M_s^0, M_s(\mathbf r, T)$ | namagnesowanie nasycenia w $0\,\mathrm{K}$ oraz lokalne w temperaturze $T$ | $\mathrm{A\,m^{-1}}$ |
| $T, T_c(\mathbf r), \tau$ | temperatura bezwzględna, lokalna temperatura Curie i stosunek $T/T_c$ | $\mathrm{K}, \mathrm{K}, 1$ |
| $\mathbf d(\mathbf r), D(\mathbf r)$ | wektor interfejsowego DMI $D(\mathbf r)\hat{\mathbf n}(\mathbf r)$ i stała DMI | $\mathrm{J\,m^{-2}}$ |
| $m_e(\tau), \nu_A, \nu_K, \nu_D$ | zredukowana magnetyzacja równowagowa i wykładniki Callena–Callena | $1$ |
| $\alpha_\parallel, \alpha_\perp, \lambda$ | podłużne, poprzeczne oraz mikroskopowe tłumienie Gilberta w LLB | $1$ |
| $\gamma_0$ | stała giromagnetyczna $\mu_0 |\gamma_e|$ | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $k_{\mathrm B}, \mu_{\mathrm{at}}, S$ | stała Boltzmanna, moment atomowy i liczba spinowa jonu | $\mathrm{J\,K^{-1}}, \mathrm{J\,T^{-1}}, 1$ |
| $B_S, B_S^{-1}$ | funkcja Brillouina i funkcja odwrotna Brillouina | $1$ |
| $\mathbf H_\parallel, \chi_\parallel$ | podłużne pole molekularne LLB i bezwymiarowa podatność podłużna | $\mathrm{A\,m^{-1}}, 1$ |
| $\Delta\phi_{\mathrm{MFM}}, Q_{\mathrm c}, k_{\mathrm c}$ | przesunięcie fazy MFM, dobroć i sztywność wspornika | $\mathrm{rad}, 1, \mathrm{N\,m^{-1}}$ |
| $q_{\mathrm{tip}}, m_{\mathrm{tip},z}, \Delta z_{\mathrm{lift}}$ | efektywny ładunek monopolowy, moment dipolowy igły i wysokość skanu | $\mathrm{A\,m}, \mathrm{A\,m^2}, \mathrm{m}$ |
| $\boldsymbol\zeta_\parallel, \mathbf H_{\mathrm{th},\perp}$ | stochastyczny szum podłużny oraz poprzeczne pole FDT w równaniu LLB | $\mathrm{s^{-1}}, \mathrm{A\,m^{-1}}$ |
| $V_i, \mathbf H_{\mathrm{tip}}$ | objętość komórki lub węzła oraz pole rozproszone igły MFM w próbce | $\mathrm{m^3}, \mathrm{A\,m^{-1}}$ |

(assumptions-and-validity)=
## 4. Założenia, ograniczenia modelu i zakres ważności

1. **Warunek regularności powłoki:** grubość normalna musi spełniać $\frac{h}{2}\max(|\kappa_1|,|\kappa_2|) < 1$, w przeciwnym razie odwzorowanie $\mathbf r_0 + \xi\hat{\mathbf n}_0$ generuje samoprzecinające się czworościany i zostaje odrzucone w preflightcie geometrii (`WrinkleShell`).
2. **Skala ciągła vs atomistyczna:** międzywarstwowe oddziaływanie vdW o odstępie $d_{\mathrm{vdW}} = 6.85\,\text{\AA}$ w płatkach o grubości $h \ge 7\,\mathrm{nm}$ ($\ge 10$ warstw) jest przybliżane ciągłym tensorem $\mathbf A(\mathbf r)$ ($A_\parallel \gg A_\perp$). Monowarstwy ($h < 2\,\mathrm{nm}$) należy modelować jako pojedynczą warstwę bez składowej normalnej gradientu lub na siatce dwuwymiarowej.
3. **Granice Poziomu 4A (Callen–Callen + LLG):** poprawny do stanów równowagowych w ustalonej temperaturze $T$ z dala od bardzo szybkich procesów termicznych i bez dynamiki podłużnej; komórki/węzły o $M_s = 0$ nie generują momentu LLG i zwracają dokładnie $\mathbf H_{\mathrm{eff}} = \mathbf 0, \partial_t\mathbf m = \mathbf 0$.
4. **Granice Poziomu 4B (LLB):** ważne dla $0 \le T < 2 T_c$ przy przybliżeniu pola średniego (Brillouin–Landau). Na izotermie $T = T_c(\mathbf r)$ zbieżność równowagowa zwalnia krytycznie, a blisko $T \ll T_c$ podłużna sztywność $\propto \chi_\parallel^{-1}$ rośnie gwałtownie, dlatego dla FEM zalecany jest adaptacyjny integrator `rk23`. Szablon 18-sąsiadowy FDM zachowuje bezwarunkową monotoniczność wyłącznie przy spełnieniu warunku dodatniości wag osiowych $A_{aa} \ge \sum_{b\neq a}|A_{ab}|\Delta_a/\Delta_b$.

(python-api)=
## 5. Kontrakt Python API i wykonywalny przykład etapowy

Wszystkie rozszerzenia są zaimplementowane w kanonicznym przepływie stage-first FullMaga bez naruszania istniejącego DSL:

| Python API | Typ | Domyślnie | Jednostka SI | Walidacja | Znaczenie | Wsparcie backendów | Pole w `ProblemIR` |
|---|---|---|---|---|---|---|---|
| `fm.WrinkleShell.thickness` | `float` | `required` | $\mathrm{m}$ | `finite and > 0; h/2 * max(|kappa|) < 1` | stała grubość normalna powłoki | FEM CPU/GPU (`tet4` OCC + PBC), FDM CPU/GPU (z T0+ PBC) | `geometry.entries[].thickness` |
| `Material.A_perp` | `float lub MaterialParameterField lub None` | `None` | $\mathrm{J\,m^{-1}}$ | `finite and >= 0; None oznacza izotropię A_perp = A` | składowa międzywarstwowa tensora $\mathbf A(\mathbf r)$ wzdłuż $\hat{\mathbf n}(\mathbf r)$ | FEM CPU/GPU (kwadratura P1 CSR), FDM CPU/GPU FP64 (18-sąs.) | `materials[].exchange_stiffness_perp` / `material_parameter_fields[parameter="aex_perp"]` |
| `Material.Tc_field` | `float lub MaterialParameterField lub None` | `None` | $\mathrm{K}$ | `finite and > 0` | lokalna temperatura Curie $T_c(\mathbf r)$ (np. z mapy odkształcenia) | FEM CPU/GPU FP64, FDM CPU/GPU FP64 (`FP32` fail-closed) | `materials[].curie_temperature` / `material_parameter_fields[parameter="tc"]` |
| `study.thermodynamics.scaling` | `StrainThermodynamicLaw lub None` | `None` | $1$ | parametry $T_{c,0} > 0, \nu_{A,K,D} > 1$, skończona temperatura kąpieli $T \ge 0$ | przeskalowanie Callena–Callena + dopuszczenie $M_s(\mathbf r, T) \ge 0$ na poddomenie PM | FEM CPU/GPU FP64, FDM CPU/GPU FP64 (`allow_zero_ms`) | `thermodynamics.scaling` |
| `study.llb` | `LLBDynamics` | `None` | $1$ | temperature >= 0, spin_s > 0, lambda_damp > 0 | bezosobliwościowe ciągłe równanie LLB w $\mathbb R^3$ z polem Brillouina–Landaua | FEM CPU/GPU FP64 (Heun/RK23), FDM CPU/GPU FP64 (Heun; `FP32` fail-closed) | `study.dynamics` (`kind: "llb"`) |
| `study.dipolar_tip_field` | `DipolarTipField` | `None` | $\mathrm{A\,m^2}, \mathrm{A\,m}$ | skończona pozycja $\mathbf r_{\mathrm{tip}}$ poza ciałem magnetycznym, skończone $\mathbf m_{\mathrm{tip}}, q_{\mathrm{tip}}$ | statyczne wzajemne pole rozproszone dipolowo-monopolowej igły MFM w próbce | FEM CPU/GPU FP64, FDM CPU/GPU FP64 (planner `resolve_dipolar_tip_field_bases`) | `energy_terms[]` (`kind: "dipolar_tip_field"`) |
| `fm.analysis.compute_mfm_lift_scan` | `callable` | `lift_m=40e-9` | $\mathrm{m}$ | lift_m > 0, powierzchnia nad $z_{\mathrm{top}}$ bez kolizji z ciałem 3D | postprocesor dual-pass fazy MFM po zakrzywionej powierzchni z 1D/2D PBC | postprocessing FEM/FDM (Python + OpenAPI v2 + Control Room) | poza IR (postprocessing) |

```python
# %% Study, PBC, and curved CGT vdW wrinkle geometry
import fullmag as fm

nm = 1.0e-9
study = fm.study("cgt_strained_wrinkle_pbc")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")
study.pbc(x=False, y=True, z=False, demag="periodic_airbox_k0")

# %% Curvilinear normal-offset shell with local normal, inhomogeneous DMI, and spatial Tc(r)
wrinkle = fm.WrinkleShell(
    width=600 * nm,
    period_y=80 * nm,
    thickness=25 * nm,
    profile="50e-9 * exp(-(x*x) / (2 * (175e-9)**2))",
    name="cgt_wrinkle",
)
body = study.geometry(wrinkle, name="cgt")
normal = fm.fields.surface_normal(polarity="outward")
tc_expr = "61.0 + 200.0 * exp(-(x*x) / (2 * (150e-9)**2))"
dind_expr = "3.0e-4 * exp(-(x*x) / (2 * (150e-9)**2))"

body.Ms = 1.8e5
body.Aex = 1.5e-12
body.A_perp = 1.5e-13
body.Ku1 = 1.0e5
body.anisU = normal
body.Dind = fm.fields.function(dind_expr)
body.dmi_interface_normal = normal
body.Tc = 61.0
body.Tc_field = fm.fields.function(tc_expr)
body.m = fm.texture.uniform((0.0, 0.0, 1.0))

study.exchange()
study.demag(realization="poisson_robin")
study.thermodynamics.scaling = fm.StrainThermodynamicLaw(tc0_k=61.0, temperature_k=100.0)
study.dipolar_tip_field(
    position_m=(0.0, 0.0, 102.5 * nm),
    moment_Am2=(0.0, 0.0, -4.0e-17),
    monopole_Am=-1.2e-8,
)

# %% LLB stage at 100 K above bulk Tc = 61 K
study.llb(temperature=100.0, spin_s=1.5, lambda_damp=0.02, integrator="rk23")
study.stages.add_run(stage_id="equilibrate_100k", until=2.0e-10)
```

(problem-ir)=
## 6. Reprezentacja `ProblemIR` i normalizacja

Każdy wyżej wymieniony parametr obniża się kanonicznie do `ProblemIR` (zweryfikowano bezpośrednio przez `study.to_ir()`):
- `geometry.entries[]` zapisuje prymityw `"kind": "wrinkle_shell"` z parametrami `width`, `period_y`, `thickness`, `profile_expr`, `membrane_strain`, `c13_over_c33` i `z0`.
- `materials[]` zapisuje skalarne `exchange_stiffness_perp` ($A_\perp$) i `curie_temperature` ($T_{c,0}$), natomiast pola przestrzenne (`aex_perp`, `tc`, `dind`, `anisotropy_axis`) trafiają do `material_parameter_fields[]` z wyrażeniami `field_expr.v1`, deskryptorem `surface_normal` lub zasobami `sampled`.
- `thermodynamics` zapisuje `allow_zero_ms` oraz obiekt `scaling` (`StrainThermodynamicLawIR`); po jego włączeniu (lub dla dynamiki LLB) walidacja `validate_material_fields` dopuszcza $M_s \ge 0$ na poddomenie paramagnetycznej $\Omega_{\mathrm{PM}}$, zachowując twardą blokadę dla $M_s < 0$ i `NaN`/`Inf`.
- `energy_terms[]` rejestruje `"kind": "interfacial_dmi"` (z `interface_normal_field`) oraz `"kind": "dipolar_tip_field"` (`position_m`, `moment_Am2`, `monopole_Am`), obniżane przez planner (`resolve_dipolar_tip_field_bases`) do statycznej bazy pola Zeemana.
- `study.dynamics` zapisuje wariant `"kind": "llb"` obok `"llg"` (`temperature_k`, `spin_s`, `lambda_damp`, `mu_at`, `integrator`, `stochastic`, `m_reg`), a planner ustawia politykę projekcji `FdmProjectionPolicyIR::Unprojected` w $\mathbb R^3$.

Kanoniczny zserializowany fragment `ProblemIR` wygenerowany bezpośrednio przez `study.to_ir()` dla powyższego skryptu:

```json
{
  "geometry": {
    "entries": [
      {
        "name": "cgt_geom",
        "kind": "wrinkle_shell",
        "width": 6e-07,
        "period_y": 8e-08,
        "thickness": 2.5e-08,
        "profile_expr": "50e-9 * exp(-(x*x) / (2 * (175e-9)**2))",
        "membrane_strain": 0.0,
        "c13_over_c33": 0.25,
        "z0": 0.0
      }
    ]
  },
  "materials": [
    {
      "name": "mat_cgt",
      "saturation_magnetisation": 180000.0,
      "exchange_stiffness": 1.5e-12,
      "exchange_stiffness_perp": 1.5e-13,
      "uniaxial_anisotropy": 100000.0,
      "curie_temperature": 61.0
    }
  ],
  "material_parameter_fields": [
    {
      "assignment_id": "cgt:object:anisotropy_axis",
      "owner_object": "cgt",
      "parameter": "anisotropy_axis",
      "value": { "kind": "surface_normal", "polarity": "outward", "source": "auto" }
    },
    {
      "assignment_id": "cgt:object:dind",
      "owner_object": "cgt",
      "parameter": "dind",
      "value": {
        "kind": "function",
        "function": {
          "expression_version": "field_expr.v1",
          "outputs": ["3.0e-4 * exp(-(x*x) / (2 * (150e-9)**2))"]
        },
        "frame": "object"
      }
    },
    {
      "assignment_id": "cgt:object:tc",
      "owner_object": "cgt",
      "parameter": "tc",
      "value": {
        "kind": "function",
        "function": {
          "expression_version": "field_expr.v1",
          "outputs": ["61.0 + 200.0 * exp(-(x*x) / (2 * (150e-9)**2))"]
        },
        "frame": "object"
      }
    }
  ],
  "pbc": {
    "axes": ["open", "periodic", "open"],
    "demag": "periodic_airbox_k0"
  },
  "thermodynamics": {
    "allow_zero_ms": true,
    "scaling": {
      "tc0_k": 61.0,
      "nu_a": 1.8,
      "nu_k": 3.0,
      "nu_d": 1.8,
      "kuzmin_s": 1.6,
      "kuzmin_beta": 0.36,
      "allow_zero_ms": true,
      "chi_pm_curie_constant_k": 0.0,
      "temperature_k": 100.0
    }
  },
  "energy_terms": [
    { "kind": "exchange" },
    { "kind": "demag", "realization": "poisson_robin" },
    {
      "kind": "interfacial_dmi",
      "D": 0.0,
      "interface_normal_field": { "kind": "surface_normal", "polarity": "outward", "source": "auto" }
    },
    {
      "kind": "dipolar_tip_field",
      "position_m": [0.0, 0.0, 1.025e-07],
      "moment_Am2": [0.0, 0.0, -4e-17],
      "monopole_Am": -1.2e-08
    }
  ],
  "study": {
    "kind": "time_evolution",
    "dynamics": {
      "kind": "llb",
      "gyromagnetic_ratio": 221100.0,
      "integrator": "rk23",
      "temperature_k": 100.0,
      "spin_s": 1.5,
      "lambda_damp": 0.02,
      "mu_at": 2.78220302349e-23,
      "stochastic": false,
      "m_reg": 1e-12
    }
  }
}
```

(round-trip-and-failure-semantics)=
## 7. Semantyka round-trip i reguły odrzuceń

- **Requested intent (żądana intencja):** `ProblemIR` przechowuje niezmodyfikowane żądanie użytkownika (`WrinkleShell`, `A_perp`, `Tc_field`, `thermodynamics`, `llb`, `dipolar_tip_field`, `pbc`), zachowując pełny round-trip Python ↔ IR ↔ UI oraz eksport kanonicznego skryptu.
- **Resolved execution (rozwiązane wykonanie):** planner rejestruje w proweniencji wybrany tor (`fdm-cpu`, `fdm-gpu`, `fem-cpu`, `fem-gpu`), aktywny operator wymiany (`isotropic` vs `vdw_tensor_csr` / `vdw_18neighbor`), model termodynamiczny (`none`, `callen_callen_pm_mask`, `llb_brillouin_landau`), maskę stopni ferromagnetycznych, kanonikalizację pól na periodycznych parach węzłów (`canonicalize_field_over_periodic_node_pairs`) oraz diagnostykę monotoniczności szablonu FDM.
- **Validation errors (błędy walidacji):** ujemne lub nieskończone $A_\perp, T_c, T, \lambda, S$, osobliwość ogniskowa powłoki ($\frac{h}{2}\max|\kappa| \ge 1$), niezgodność periodyczności na parach ścian brzegowych przy włączonym PBC, użycie $M_s = 0$ bez flagi `allow_zero_ms` / trybu LLB, umieszczenie igły `DipolarTipField` w kolizji z ciałem magnetycznym oraz $\Delta z_{\mathrm{lift}} \le 0$ lub kolizja skanu MFM z ciałem 3D (`MfmCollisionError`) podlegają twardemu odrzuceniu przed startem solvera/postprocesora.
- **Unsupported combinations (kombinacje nieobsługiwane):** na wszystkich ścieżkach pozostają odrzucane **fail-closed** (bez cichej degradacji do modelu izotropowego ani fallbacku GPU→CPU):
  - precyzja `FP32` na `FDM GPU` i `FEM GPU` dla heterogenicznych pól ($A_\perp, D(\mathbf r), T_c(\mathbf r)$), krzywoliniowych normalnych, PBC i LLB (`cuda_heterogeneous_material_error`, `llb_requires_fp64`);
  - siatka `pure_prism_p2` z włączonym PBC w FEM (PBC FEM wymaga `tet4` i jawnego `demag="periodic_airbox_k0"`);
  - pełna korekcja brzegowa `boundary_correction="full"` (`T1`) z włączonym PBC w FDM (obsługiwane jest `T0+` / `subcell_apertures` poprzez `compute_boundary_geometry_periodic`).

(discrete-realization)=
## 8. Dyskretyzacja i realizacja w czterech torach solvera

| Solver | Urządzenie | Stan implementacji | Dyskretyzacja anizotropowego $A_{\parallel,\perp}$, $\mathbf d(\mathbf r)$, termodynamiki i PBC | Granice i wymagania |
|---|---|---|---|---|
| `FDM` | `CPU` | zaimplementowany (`implemented`) | Zachowawczy 18-sąsiadowy operator dywergencyjny `cell_vdw_exchange_field` (6 osiowych + 12 przekątnych ściennych) ze szwami PBC i cut-cell `T0+` (`compute_boundary_geometry_periodic`); krzywoliniowe DMI Bond-Moriya ze zmiennym $D(\mathbf r)$; maska paramagnetyczna $M_s \ge 0$ i nieprojekcyjny integrator Heuna LLB w $\mathbb R^3$ (`llb_heun_step_buf`). | Zweryfikowane testami `fullmag-engine` (8/8) i `fullmag-plan` (771/771); zachowuje bezwarunkową monotoniczność przy $A_{aa} \ge \sum_{b\neq a}|A_{ab}|\Delta_a/\Delta_b$. |
| `FDM` | `GPU` | zaimplementowany (`implemented`) | FP64 SoA 18-sąsiadowy kernel `vdw_exchange_field_fp64_kernel` + Bond-Moriya z przestrzennym `D_field`, odblokowana bramka `dmi_variable_exchange` wyłącznie dla FP64 (`cuda_heterogeneous_material_error`), maska $M_s \ge 0$ oraz kernele FP64 LLB Heuna bez rzutowania na $S^2$ (`llb_rhs_fp64_kernel`, `launch_llb_heun_step_fp64`). | Zweryfikowane na `RTX 4080 SUPER` (`CTest 3/3` + `compute-sanitizer`: `0 errors`); `FP32` dla heterogenicznego $A, D$, LLB i PBC odrzucane fail-closed. |
| `FEM` | `CPU` | zaimplementowany (`implemented`) | Montaż jednej macierzy rzadkiej $P_1$ $(K_A)_{ij} = \sum_e V_e \mathbf g_{e,i}^\top \mathbf A_e \mathbf g_{e,j}$ (`VdwExchangeTensorCoefficient` w `initialize_exchange_operator_mfem`, bezwarunkowo SPD/PSD); kwadratura CSR DMI z węzłowym `Dind_field`; `validate_material_fields` z `allow_zero_ms`; `periodic_airbox_k0`; solver LLB w $\mathbb R^3$ (`llb_math.hpp`, `llb_rhs_aos`). | Zweryfikowane przez `CTest 4/4` i bezpośredni parytet `FEM CPU` vs `FEM GPU` FP64 w `Task 8` CGT ($85\,\mathrm{K}$); bez efektów schodkowych na dowolnych powłokach `tet4`. |
| `FEM` | `GPU` | zaimplementowany (`implemented`) | Identyczny montaż macierzy $K_A$ i wektorów krawędzi CSR $\mathbf d_{ij}$ na hoście + niezmienione kernele SpMV CUDA (`exchange` i `dmi`); periodyczny `cuDSS` / `hypre_krylov` FP64; fuzjowany krok CUDA FP64 RK23/Heun dla LLB (`llb_rhs_fused_kernel`, współdzielone `llb_math.hpp`). | Zweryfikowane na `RTX 4080 SUPER` (`sm_89`, `cuDSS` FP64): `CTest 4/4`, `compute-sanitizer` (`0 errors`) oraz `Task 8` CGT (`9/9`); wymuszone FP64 i `tet4` pod PBC (`pure_prism_p2` z PBC fail-closed). |

### Dyskretyzacja macierzy FEM $K_A$ oraz 18-sąsiadowego operatora FDM

Dla elementu czworościennego $P_1$ (`tet4`) w FEM lokalny wkład do macierzy sztywności wyraża się wprost przez gradienty funkcji kształtu $\nabla\phi_{e,a}$:

```{math}
:label: eq-vdw-fem-stiffness-assembly
(K_A)_{ij} = \sum_{e \ni i, j} \int_e \left(\nabla\phi_{e,i}\right)^\mathsf T \mathbf A(\mathbf x)\left(\nabla\phi_{e,j}\right)\,\mathrm dV,
\qquad
\mathbf R_i^{\mathrm{ex}} = 2 \sum_{j \in \mathcal N(i)} (K_A)_{ij}\,\mathbf m_j.
```

W metodzie FDM rozkład tensora symetrycznego wzdłuż wiązań osiowych $a\in\{x,y,z\}$ oraz 12 przekątnych ściennych $\mathbf s_{ab}^{\pm} = \Delta_a\hat{\mathbf e}_a \pm \Delta_b\hat{\mathbf e}_b$ daje ścisłą postać dywergencyjną:

```{math}
:label: eq-vdw-fdm-18neighbor-stencil
G^{\mathrm{ax}}_{i, a} = \frac{V_{\mathrm{cell}}}{\Delta_a^2}\left(A_{aa,i} - \sum_{b\neq a}|A_{ab,i}|\frac{\Delta_a}{\Delta_b}\right),
\qquad
G^{\mathrm{diag}}_{i, (a,b,\pm)} = \frac{V_{\mathrm{cell}}}{\Delta_a\Delta_b}\,\max\!\left(0, \pm A_{ab,i}\right),
```

z zachowaniem dokładnej antysymetrii i symetrii parowej $G_{ij} = \frac{1}{2}(G_i + G_j)$, oraz z jawnym warunkiem dodatniości wag osiowych $A_{aa} \ge \sum_{b\neq a}|A_{ab}|\Delta_a/\Delta_b$.

(implementation-mapping)=
## 9. Mapowanie na kod i podział odpowiedzialności

Wszystkie pięć podzespołów zrealizowano wzdłuż warstw architektury Fullmaga:
- **Python DSL, geometria OCC/Gmsh i postprocesor MFM:** `packages/fullmag-py/src/fullmag/model/{geometry,structure,dynamics,energy}.py`, `packages/fullmag-py/src/fullmag/meshing/_gmsh_occ.py` oraz `packages/fullmag-py/src/fullmag/analysis/mfm.py`.
- **Rust IR, planner i bramki możliwości:** `crates/fullmag-ir/src/{model,study,plan}.rs` oraz `crates/fullmag-plan/src/{boundary_geometry,fdm,fem,material}.rs` (w tym `resolve_dipolar_tip_field_bases` i `canonicalize_field_over_periodic_node_pairs`).
- **Natywny backend FEM CPU/GPU (MFEM + CUDA FP64):** `native/include/fullmag_fem.h` (`fullmag_fem_backend_create_v7`), `backends/fem/core/{fem_material_fields.cpp,llb_math.hpp}`, `backends/fem/cpu/mfem/interactions/exchange_operator.cpp`, `backends/fem/cpu/mfem/integrators/llb_integrator.cpp`, `backends/fem/gpu/cuda/integrators/rk/rk_llb_fp64.cu` oraz eksport `demag_phi`/`H_demag` w `backends/fem/cpu/mfem/runtime/state_io.cpp`.
- **Natywny backend FDM CPU/GPU (Rust + CUDA FP64):** `native/include/fullmag_fdm.h` (`FULLMAG_FDM_CAPABILITY_VDW_THERMO_LLB_V1`), `crates/fullmag-engine/src/fdm/cpu/{fields/exchange.rs,llb.rs}` oraz `backends/fdm/gpu/cuda/{interactions/exchange_fp64.cu,integrators/llb_heun_fp64.cu}`.
- **OpenAPI v2 i Control Room UI:** `crates/fullmag-api/src/analysis/mfm_lift_scan.rs` (`POST /v2/sessions/current/analysis/extensions/mfm-lift-scan`) oraz `apps/control-room/src/modules/analysis-postprocess/components/MfmLiftScanPanel.tsx` wraz z inspektorami obiektu/materiału/fizyki.
- **Wyrocznie analityczne i kwalifikacyjne:** `scripts/test_strained_vdw_wrinkle_physics_analytics.py`, `packages/fullmag-py/tests/test_mfm_analysis_and_tip_field.py` oraz `tests/physics/strained_vdw_cgt_wrinkle/`.

(validation)=
## 10. Strategia weryfikacji, wyrocznie i dowody wykonania

1. **Testy symboliczno-analityczne (`pytest scripts/test_strained_vdw_wrinkle_physics_analytics.py` — `6/6 PASSED`):**
   - dokładny dowód `SymPy` jakobianu $\det\mathbf J(\xi) = \sqrt{g}(1 - 2H\xi + K\xi^2)$ dla ogólnej powłoki Monge’a i kalibracja odkształceń $1.3\%\text{–}2.3\%$ dla CGT ($h = 25\,\mathrm{nm}$),
   - dowód symetrii, dodatniej półokreśloności, zerowania na stanie jednorodnym i zgodności gradientu ($< 10^{-9}$) dla `FEM` $K_A$ i `FDM` 18-sąsiadowego (w tym test nachylonego pod $45^\circ$ grzbietu z $A_\parallel = 10 A_\perp$, w którym naiwny 6-sąsiadowy szablon zawyża energię $> 400\%$),
   - test różnic centralnych dla jednocześnie zmiennych $D(\mathbf r)$ i $\hat{\mathbf n}(\mathbf r)$ oraz zgodność z $\mathbf m\times\nabla\times\mathbf d$,
   - bezosobliwościowe wygaszenie pól w granicy $\tau \to 1^-$ i poprawne wygaszanie $M_s = 0$ na skrzydłach paramagnetycznych,
   - dowód `SymPy` kasowania $1/m^2$ w LLB dla $T \ge T_c$, dokładnego współczynnika sześciennego $a_3 = \frac{9S(2S^2+2S+1)}{10(S+1)^3}$, ciągłości serii Maclaurina–Bernoulliego w $m = 10^{-4}$ ($< 10^{-11}$), dokładnego $\operatorname{atanh}(m)/m$ dla $S = 1/2$ ($< 10^{-12}$), stabilności ściany nasycenia w $4\,\mathrm{K}$ ($T_c \in \{61, 126, 331\}\,\mathrm{K}$) i prawa Curie–Weissa $\chi_\parallel \propto (T - T_c)^{-1}$ ($< 0.1\%$),
   - zgodność analitycznych pochodnych $\partial_z H_z, \partial_z^2 H_z$ z różnicami centralnymi ($< 10^{-7}$) oraz odtworzenie niemonotonicznego maksimum kontrastu fazy MFM powyżej $T_c^{\mathrm{bulk}} = 61\,\mathrm{K}$.
2. **Kontrakty Python DSL, siatkowania OCC i postprocesora MFM (`15/15 PASSED`):**
   - `packages/fullmag-py/tests/test_wrinkle_shell_geometry.py` (`7/7`): blokada osobliwości ogniskowej, odkształcenie rozciągające grzbietu, round-trip `ProblemIR`, periodyczna siatka OCC i wspólny periodyczny airbox;
   - `packages/fullmag-py/tests/test_mfm_analysis_and_tip_field.py` (`8/8`): pochodne 4. rzędu vs analityka ($\sim 10^{-9}$), zbieżność replik 1D/2D PBC, skan zakrzywiony vs błędny skan płaski, blokada kolizji `MfmCollisionError`, parytet FEM (`tet4`/`prism6`) vs FDM przy $M_s = 0$ i LLB, cross-check z airboxem FEM (`H_demag`, `demag_phi`) oraz niemonotoniczny pik Fig. 2g.
3. **Rust IR, Planner i FFI (`876+ PASSED`):** pełne testy jednostkowe i integracyjne `fullmag-ir`, `fullmag-fem-sys` (`44/44`), `fullmag-fdm-sys` (`61/61`) oraz `fullmag-plan` (`771/771`, w tym `compute_boundary_geometry_periodic`, `resolve_dipolar_tip_field_bases` i `canonicalize_field_over_periodic_node_pairs`).
4. **Natywne testy kontraktowe FDM CPU i FDM GPU (`NVIDIA GeForce RTX 4080 SUPER`):**
   - `fullmag-engine` FDM CPU (`8/8`): samosprzężoność 18-sąsiadowego operatora vdW, zbocze $45^\circ$, maskowanie $M_s = 0$, ciągłość LLB przez $T_c(\mathbf r)$, stabilność w $4\,\mathrm{K}$ i szum FDT;
   - CTest `3/3` (`fdm_vdw_llb_cuda_runtime`, `fdm_curvilinear_dmi_cuda_runtime`, `fdm_plan_desc_sentinel_contract`) oraz `compute-sanitizer --tool memcheck`: `0 errors` na obu suitach CUDA.
5. **Natywne testy kontraktowe FEM CPU i FEM GPU (`NVIDIA GeForce RTX 4080 SUPER`, `sm_89`, `cuDSS` FP64):**
   - CTest `4/4` (`fem_dmi_weak_residual`, `fem_curvilinear_dmi_contract`, `fem_exchange_vdw_contract`, `fem_llb_cuda_contract`) oraz `compute-sanitizer --tool memcheck`: `0 errors` na wszystkich trzech suitach CUDA.
6. **End-to-end kwalifikacja fizyczna CGT nanowrinkle (`tests/physics/strained_vdw_cgt_wrinkle/` — `9/9 PASSED`, `0 skipped` na `RTX 4080 SUPER` FP64):**
   - `test_fig2g_native_runtime_temperature_sweep_and_mfm_peak[fem-gpu]`: pełne 3D przemiatanie $T \in \{4, 75, 85, 140\}\,\mathrm{K}$ na periodycznej powłoce CGT z airboxem (`cuDSS` FP64, adaptacyjne `rk23` LLB), wykazujące pełne namagnesowanie skrzydeł i grzbietu w $4\,\mathrm{K}$, lokalizację na grzbiecie powyżej $T_c^{\mathrm{bulk}} = 61\,\mathrm{K}$ oraz ponad 12-krotny wzrost kontrastu fazy MFM ($0.61^\circ \to 7.41^\circ$) na grzbiecie (Fig. 2g z O’Neill *et al.* 2023);
   - `test_fig2g_native_fem_gpu_vs_cpu_fp64_parity`: bezpośredni parytet `FEM GPU` FP64 (`cuDSS`) vs `FEM CPU` FP64 w $85\,\mathrm{K}$;
   - `test_figs17_native_runtime_rt_tip_switching_qualification[fem-gpu]`: remanencja grzbietu w $293\,\mathrm{K}$, lokalne odwrócenie polaryzacji piramidalną igłą CoCr (`DipolarTipField`: monopol + dipol) i przywrócenie polaryzacji igłą przeciwną wraz ze zmianą znaku fazy MFM nad grzbietem (Fig. S17).
7. **OpenAPI v2 i Control Room UI:** testy jednostkowe Rust dla `evaluate_mfm_lift_scan`, `pnpm typecheck` (`0 errors`), `eslint` (`0 errors`), Vitest (`314/314`) oraz weryfikacja w żywym Chromium WebGL.

(limitations)=
## 11. Znane ograniczenia i prace odroczone

- End-to-end kwalifikacja 3D `Task 8` (`Fig. 2g`, `Fig. S17`) została wykonana na `FEM GPU` FP64 i sparowana w $85\,\mathrm{K}$ z `FEM CPU` FP64; ścieżki `FDM CPU` i `FDM GPU` FP64 przeszły pełne natywne testy kontraktowe operatorów i integratora LLB (z `compute-sanitizer`), natomiast dla zakrzywionej powłoki CGT o stromych zboczach i $A_\parallel = 10 A_\perp$ (gdzie siatka kartezjańska FDM narusza warunek monotoniczności $A_{aa} \ge \sum_{b\neq a}|A_{ab}|\Delta_a/\Delta_b$) kanonicznym solverem produkcyjnym pozostaje konforemny `FEM` `tet4`.
- Dwustronne samouzgodnione sprzężenie mechanicznego wyboczenia powłok (elementy powłokowe / bifurkacja nieliniowa) z dynamiczną zmianą $T_c(\boldsymbol\varepsilon(t))$ pozostaje poza zakresem tej fazy — odkształcenia zadawane są statycznie z kinematyki Kirchhoffa–Love’a lub importu.
- Pełna atomistyczna dynamika dyskretnych $36$ warstw vdW wzdłuż grubości z fluktuacjami krytycznymi poza przybliżeniem pola średniego (wykładnik krytyczny $\beta \approx 0.325\text{–}0.367$ vs MFA $\beta = 0.5$) może zostać uwzględniona fenomenologicznie poprzez kalibrację $m_e(\tau)$ Kuz’mina w Poziomie 4A.
- Wieloskalowa kwalifikacja release oraz publikacja wynikowej strony na portalu `public_docs/site` pozostają odrębnymi bramkami.

(scientific-bibliography)=
## 12. Bibliografia naukowa

1. A. O’Neill, S. Rahman, Z. Zhang, P. Schoenherr, T. Yildirim, B. Gu, G. Su, Y. Lu i J. Seidel, “Enhanced Room Temperature Ferromagnetism in Highly Strained 2D Semiconductor $\mathrm{Cr}_2\mathrm{Ge}_2\mathrm{Te}_6$,” *ACS Nano* **17**(1), 735–742 (2023), [doi:10.1021/acsnano.2c10209](https://doi.org/10.1021/acsnano.2c10209).
2. D. A. Garanin, “Fokker-Planck and Landau-Lifshitz-Bloch equations for classical ferromagnets,” *Physical Review B* **55**(5), 3050–3057 (1997), [doi:10.1103/PhysRevB.55.3050](https://doi.org/10.1103/PhysRevB.55.3050).
3. R. F. L. Evans, D. Hinzke, U. Atxitia, U. Nowak, R. W. Chantrell i O. Chubykalo-Fesenko, “Stochastic form of the Landau-Lifshitz-Bloch equation,” *Physical Review B* **85**(1), 014433 (2012), [doi:10.1103/PhysRevB.85.014433](https://doi.org/10.1103/PhysRevB.85.014433).
4. H. B. Callen i E. Callen, “The present status of the temperature dependence of magnetocrystalline anisotropy, and the $l(l+1)/2$ power law,” *Journal of Physics and Chemistry of Solids* **27**(8), 1271–1285 (1966), [doi:10.1016/0022-3697(66)90012-6](https://doi.org/10.1016/0022-3697(66)90012-6).
5. M. D. Kuz’min, “Shape of Temperature Dependence of Spontaneous Magnetization of Ferromagnets: Quantitative Analysis,” *Physical Review Letters* **94**(10), 107204 (2005), [doi:10.1103/PhysRevLett.94.107204](https://doi.org/10.1103/PhysRevLett.94.107204).
6. Y. Gaididei, V. P. Kravchuk i D. D. Sheka, “Curvature Effects in Thin Magnetic Shells,” *Physical Review Letters* **112**, 257203 (2014), [doi:10.1103/PhysRevLett.112.257203](https://doi.org/10.1103/PhysRevLett.112.257203).
7. J. Mulkers, B. Van Waeyenberge i M. V. Milošević, “Effects of spatially engineered Dzyaloshinskii-Moriya interaction in ferromagnetic films,” *Physical Review B* **95**, 144401 (2017), [doi:10.1103/PhysRevB.95.144401](https://doi.org/10.1103/PhysRevB.95.144401).
8. K. M. Lebecki, M. J. Donahue i M. Gutowski, “Periodic boundary conditions for demagnetization interactions in micromagnetic simulations,” *Journal of Physics D: Applied Physics* **41**(17), 175005 (2008), [doi:10.1088/0022-3727/41/17/175005](https://doi.org/10.1088/0022-3727/41/17/175005).

(source-code-index)=
## 13. Indeks kodu źródłowego

| Równanie / Kontrakt | Ścieżka | Symbol | Odpowiedzialność | Lane | Stan dowodu |
|---|---|---|---|---|---|
| Kinematyka normal-offset i odkształcenia KL | `scripts/test_strained_vdw_wrinkle_physics_analytics.py` | `normal_offset_shell_kinematics_and_strain` | symboliczna i numeryczna weryfikacja jakobianu powłoki i odkształceń zginających | weryfikacja analityczna | `verified_analytical_and_numerical_test` |
| Montaż FEM $P_1$ tensora wymiany vdW | `scripts/test_strained_vdw_wrinkle_physics_analytics.py` | `assemble_fem_tet4_vdw_anisotropic_exchange` | weryfikacja symetrii, PSD i gradientu macierzy $K_A$ | FEM weryfikacja | `verified_analytical_and_numerical_test` |
| Zachowawczy szablon 18-sąs. FDM vdW | `scripts/test_strained_vdw_wrinkle_physics_analytics.py` | `fdm_18neighbor_vdw_anisotropic_exchange` | weryfikacja poprawnej dywergencji na zboczach $45^\circ$ i progu monotoniczności | FDM weryfikacja | `verified_analytical_and_numerical_test` |
| Niejednorodne krzywoliniowe DMI $D(\mathbf r)\hat{\mathbf n}(\mathbf r)$ | `scripts/test_strained_vdw_wrinkle_physics_analytics.py` | `inhomogeneous_curvilinear_dmi_gradient_check` | weryfikacja wariacyjna członu Mulkersa i braku momentu na $\mathbf m_0$ | FDM/FEM weryfikacja | `verified_analytical_and_numerical_test` |
| Skalowanie Callena–Callena i maska $M_s \ge 0$ | `scripts/test_strained_vdw_wrinkle_physics_analytics.py` | `callen_callen_scaling_and_paramagnetic_mask` | weryfikacja granicy $\tau\to 1^-$ i wygaszania poddomeny paramagnetycznej | termodynamika weryfikacja | `verified_analytical_and_numerical_test` |
| Bezosobliwościowe LLB Brillouina–Landaua | `scripts/test_strained_vdw_wrinkle_physics_analytics.py` | `brillouin_landau_llb_rhs_and_equilibrium` | weryfikacja kasowania $1/m^2$, ciągłości serii w $m = 10^{-4}$, $4\,\mathrm{K}$ i prawa Curie–Weissa | LLB weryfikacja | `verified_analytical_and_numerical_test` |
| Okresowe dual-pass MFM po topografii | `scripts/test_strained_vdw_wrinkle_physics_analytics.py` | `compute_periodic_terrain_following_mfm_phase` | analityczne pochodne pola i odtworzenie maksimum kontrastu powyżej $61\,\mathrm{K}$ | MFM weryfikacja | `verified_analytical_and_numerical_test` |
| Prymityw powłoki zmarszczki w DSL | `packages/fullmag-py/src/fullmag/model/geometry.py` | `class WrinkleShell` | geometria normal-offset, walidacja ogniskowa $\frac{h}{2}\max|\kappa| < 1$, odkształcenia KL i `top_surface_z` | wspólny | `implemented_source_test` |
| Prawo termodynamiczne Callena–Callena w DSL | `packages/fullmag-py/src/fullmag/model/structure.py` | `class StrainThermodynamicLaw` | walidacja i obniżenie do IR parametrów $T_{c,0}, \nu_{A,K,D}$, Kuz’mina i $M_s \ge 0$ | wspólny | `implemented_source_test` |
| Kontener termodynamiki w DSL | `packages/fullmag-py/src/fullmag/model/structure.py` | `class Thermodynamics` | rejestracja skalowania i flagi `allow_zero_ms` na poziomie studium | wspólny | `implemented_source_test` |
| Dynamika LLB w DSL | `packages/fullmag-py/src/fullmag/model/dynamics.py` | `class LLBDynamics` | konfiguracja i walidacja równania LLB w $\mathbb R^3$ (`temperature`, `spin_s`, `lambda_damp`, `rk23`/`heun`, FDT) | wspólny | `implemented_source_test` |
| Pole rozproszone igły MFM w DSL | `packages/fullmag-py/src/fullmag/model/energy.py` | `class DipolarTipField` | definicja wzajemnego pola monopolowo-dipolowej sondy MFM w próbce | wspólny | `implemented_source_test` |
| Periodyczne parowanie powierzchni Gmsh OCC | `packages/fullmag-py/src/fullmag/meshing/_gmsh_occ.py` | `_configure_axis_periodic_surfaces` | parowanie okresowych powierzchni powłoki `WrinkleShell` i wspólnego airboxa `tet4` | FEM | `implemented_source_test` |
| Postprocesor dual-pass MFM (Python) | `packages/fullmag-py/src/fullmag/analysis/mfm.py` | `compute_mfm_lift_scan` | dokładne analityczne $\partial_z H_z, \partial_z^2 \mathbf H$ z 1D/2D PBC, guard kolizji i cross-check airboxa | postprocessing FEM/FDM | `implemented_source_test` |
| Pole igły MFM (Python) | `packages/fullmag-py/src/fullmag/analysis/mfm.py` | `evaluate_dipolar_tip_field` | dokładne pole $\mathbf H_{\mathrm{tip}}(\mathbf r; \mathbf r_{\mathrm{tip}})$ z ochroną osobliwości $r' = 0$ | postprocessing FEM/FDM | `implemented_source_test` |
| Kontrakt IR termodynamiki | `crates/fullmag-ir/src/model.rs` | `ThermodynamicsIR` | serializacja `allow_zero_ms` i `StrainThermodynamicLawIR` w `ProblemIR` | wspólny | `implemented_source_test` |
| Kontrakt IR prawa skalowania | `crates/fullmag-ir/src/model.rs` | `StrainThermodynamicLawIR` | parametry Callena–Callena i Kuz’mina w `ProblemIR` | wspólny | `implemented_source_test` |
| Kontrakt IR dynamiki LLB | `crates/fullmag-ir/src/study.rs` | `DynamicsIR` | wariant `DynamicsIR::Llb` obok `Llg` w `ProblemIR` | wspólny | `implemented_source_test` |
| Kontrakt IR członów energii | `crates/fullmag-ir/src/study.rs` | `EnergyTermIR` | wariant `EnergyTermIR::DipolarTipField` oraz `InterfacialDmi` w `ProblemIR` | wspólny | `implemented_source_test` |
| Bramka FP64/FP32 heterogenicznych pól FDM | `crates/fullmag-ir/src/plan.rs` | `cuda_heterogeneous_material_error` | zezwolenie na `dmi_variable_exchange` w FP64 przy twardym fail-closed dla FP32 | FDM GPU | `implemented_source_test` |
| Periodyczna geometria brzegowa T0+ | `crates/fullmag-plan/src/boundary_geometry.rs` | `compute_boundary_geometry_periodic` | szwy periodyczne i ułamki apertur ścianek dla cut-cell `T0+` pod 1D/2D PBC | FDM CPU/GPU | `implemented_source_test` |
| Wykaz pól przestrzennych FDM | `crates/fullmag-plan/src/fdm.rs` | `fdm_spatial_material_field_names` | rejestracja obsługiwanych pól przestrzennych (`dind`, `aex_perp`, `tc`) na FDM FP64 | FDM CPU/GPU | `implemented_source_test` |
| Obniżenie pola igły MFM w plannerze | `crates/fullmag-plan/src/material.rs` | `resolve_dipolar_tip_field_bases` | ewaluacja $\mathbf H_{\mathrm{tip}}$ na węzłach FEM i komórkach FDM z kontrolą kolizji | FEM/FDM | `implemented_source_test` |
| Kanonikalizacja periodyczna pól FEM | `crates/fullmag-plan/src/material.rs` | `canonicalize_field_over_periodic_node_pairs` | zapewnienie ścisłej równości pól materiałowych na periodycznych parach węzłów PBC | FEM CPU/GPU | `implemented_source_test` |
| Walidator pól materiałowych FEM ($M_s \ge 0$) | `backends/fem/core/fem_material_fields.cpp` | `validate_material_fields` | walidacja długości, skończoności i dopuszczenie $M_s \ge 0$ dla poddomeny paramagnetycznej | FEM CPU/GPU | `verified_gpu_runtime` |
| Asembler operatora wymiany vdW MFEM | `backends/fem/cpu/mfem/interactions/exchange_operator.cpp` | `initialize_exchange_operator_mfem` | kwadraturowy montaż $P_1$ macierzy $K_A$ dla tensora $\mathbf A(\mathbf r)$ (wspólny CSR CPU/GPU) | FEM CPU/GPU | `verified_gpu_runtime` |
| Współdzielona matematyka Brillouina LLB | `backends/fem/core/llb_math.hpp` | `inv_brillouin_over_m` | bezkasacyjna seria Maclaurina–Bernoulliego 12. rzędu i bezpieczny Newton dla $B_S^{-1}(m)/m$ | FEM CPU/GPU | `verified_gpu_runtime` |
| Podłużne pole przywracające i ściana $4\,\mathrm{K}$ | `backends/fem/core/llb_math.hpp` | `longitudinal_field_coeff` | $C^\infty$ pole $\mathbf H_\parallel$ przez $T = T_c(\mathbf r)$ oraz głęboko-kriogeniczna ściana nasycenia | FEM CPU/GPU | `verified_gpu_runtime` |
| Integrator FEM CPU LLB | `backends/fem/cpu/mfem/integrators/llb_integrator.cpp` | `llb_rhs_aos` | bezosobliwościowe $\partial_t\mathbf m$ w $\mathbb R^3$ z szumem FDT na FEM CPU | FEM CPU | `verified_gpu_runtime` |
| Fuzjowany kernel CUDA FP64 LLB | `backends/fem/gpu/cuda/integrators/rk/rk_llb_fp64.cu` | `llb_rhs_fused_kernel` | fuzjowany kernel CUDA FP64 prawej strony LLB (Heun/RK23) współdzielący `llb_math.hpp` | FEM GPU | `verified_gpu_runtime` |
| Eksport `demag_phi` i `H_demag` w airboxie | `backends/fem/cpu/mfem/runtime/state_io.cpp` | `copy_demag_phi_observable_f64` | eksport zewnętrznego pola rozproszonego z airboxa FEM do weryfikacji postprocessingu MFM | FEM CPU/GPU | `verified_gpu_runtime` |
| 18-sąsiadowy operator wymiany vdW FDM CPU | `crates/fullmag-engine/src/fdm/cpu/fields/exchange.rs` | `cell_vdw_exchange_field` | zachowawczy dywergencyjny szablon 18-sąsiadowy dla $\mathbf A(\mathbf r)$ z PBC i maską $M_s = 0$ | FDM CPU | `implemented_source_test` |
| Integrator LLB Heun FDM CPU | `crates/fullmag-engine/src/fdm/cpu/llb.rs` | `llb_heun_step_buf` | nieprojekcyjny krok Heuna LLB w $\mathbb R^3$ z bezkasacyjnym $B_S^{-1}(m)/m$ i szumem FDT | FDM CPU | `implemented_source_test` |
| Kernel CUDA 18-sąsiadowej wymiany vdW | `backends/fdm/gpu/cuda/interactions/exchange_fp64.cu` | `vdw_exchange_field_fp64_kernel` | FP64 SoA 18-sąsiadowy kernel wymiany vdW z okresowymi sąsiadami PBC | FDM GPU | `verified_gpu_runtime` |
| Kernel CUDA FP64 prawej strony LLB FDM | `backends/fdm/gpu/cuda/integrators/llb_heun_fp64.cu` | `llb_rhs_fp64_kernel` | bezosobliwościowe FP64 $\partial_t\mathbf m$ LLB z szumem FDT na FDM GPU | FDM GPU | `verified_gpu_runtime` |
| Sterownik kroku Heuna LLB FDM GPU | `backends/fdm/gpu/cuda/integrators/llb_heun_fp64.cu` | `launch_llb_heun_step_fp64` | dwuetapowy nieprojekcyjny krok Heuna LLB FP64 z telemetrią | FDM GPU | `verified_gpu_runtime` |
| Serwerowy endpoint dual-pass MFM (OpenAPI v2) | `crates/fullmag-api/src/analysis/mfm_lift_scan.rs` | `evaluate_mfm_lift_scan` | natywna ewaluacja MFM po zakrzywionej powierzchni z PBC i kontrolą kolizji | API FEM/FDM | `implemented_source_test` |
| Panel MFM Lift-Scan w Control Room | `apps/control-room/src/modules/analysis-postprocess/components/MfmLiftScanPanel.tsx` | `function MfmLiftScanPanel` | interfejs konfiguracji skanu MFM, wizualizacji mapy fazy i profilu 1D | UI | `implemented_source_test` |
| Test geometrii i siatkowania `WrinkleShell` | `packages/fullmag-py/tests/test_wrinkle_shell_geometry.py` | `test_wrinkle_shell_shared_periodic_airbox_domain_mesh` | weryfikacja 7/7 geometrii normal-offset, odkształceń i periodycznego airboxa OCC | FEM/FDM testy | `implemented_source_test` |
| Test jednostkowy postprocesora MFM | `packages/fullmag-py/tests/test_mfm_analysis_and_tip_field.py` | `test_mfm_nonmonotonic_fig2g_contrast_peak_above_tc_bulk` | weryfikacja 8/8 pochodnych analitycznych, PBC, kolizji, cross-checku i piku Fig. 2g | MFM testy | `implemented_source_test` |
| Kontrakt C++/CUDA wymiany vdW FEM | `backends/fem/tests/exchange_vdw_contract.cpp` | `make_tet_box` | test `fem_exchange_vdw_contract` (zbocze $45^\circ$, $M_s = 0$, CPU/GPU parytet, `memcheck` 0 errors) | FEM CPU/GPU | `verified_gpu_runtime` |
| Kontrakt C++/CUDA LLB FEM | `backends/fem/tests/llb_cuda_contract.cpp` | `make_tet_strip` | test `fem_llb_cuda_contract` (izoterma $T_c(x)$, $4\,\mathrm{K}$, Curie–Weiss, FDT, `memcheck` 0 errors) | FEM CPU/GPU | `verified_gpu_runtime` |
| Kontrakt C++/CUDA wymiany vdW i LLB FDM | `backends/fdm/tests/vdw_llb_cuda_runtime.cpp` | `main` | test `fdm_vdw_llb_cuda_runtime` na RTX 4080 SUPER (FP64 parytet, FP32 fail-closed, `memcheck` 0 errors) | FDM GPU | `verified_gpu_runtime` |
| Scenariusz CGT nanowrinkle z PBC | `tests/physics/strained_vdw_cgt_wrinkle/scenario_cgt_wrinkle_pbc.py` | `build_cgt_wrinkle_study` | kanoniczny generator studiów CGT Fig. 2g i Fig. S17 (FEM GPU/CPU + `fullmag-bin --headless`) | FEM CPU/GPU | `verified_gpu_runtime` |
| Kwalifikacja Fig. 2g i parytetu GPU/CPU | `tests/physics/strained_vdw_cgt_wrinkle/test_cgt_temperature_sweep_and_mfm_fig2g.py` | `test_fig2g_native_runtime_temperature_sweep_and_mfm_peak` | natywne przemiatanie $4\text{–}140\,\mathrm{K}$ na RTX 4080 SUPER (`cuDSS` FP64) i pik fazy MFM $>61\,\mathrm{K}$ | FEM GPU/CPU | `verified_gpu_runtime` |
| Kwalifikacja przełączania igłą MFM Fig. S17 | `tests/physics/strained_vdw_cgt_wrinkle/test_cgt_rt_tip_switching_figs17.py` | `test_figs17_native_runtime_rt_tip_switching_qualification` | natywne odwracanie i przywracanie polaryzacji grzbietu w $293\,\mathrm{K}$ igłą CoCr na RTX 4080 SUPER | FEM GPU | `verified_gpu_runtime` |
