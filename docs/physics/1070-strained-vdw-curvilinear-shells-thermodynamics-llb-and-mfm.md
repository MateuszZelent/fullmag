# Zakrzywione naprężone powłoki 2D van der Waalsa: anizotropowa wymiana warstwowa, niejednorodne krzywoliniowe DMI, termodynamika przejścia Curie (Callen–Callen i LLB) oraz dual-pass MFM z PBC

- Status: `planned_contract` (zweryfikowano symbolicznie w `SymPy` oraz numerycznie `6/6` w `scripts/test_strained_vdw_wrinkle_physics_analytics.py`; implementacja natywna w solverach FDM/FEM rozpisana w planie wdrożenia)
- Owners: Fullmag physics, FDM, FEM, and analysis teams
- Last updated: 2026-12-16
- Audited source revision: `31e5305092288b51fa324521afd8de0fced47e16`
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

Niniejsza specyfikacja ustala kompletne równania rządzące, wariacyjne operatory dyskretne (FEM i FDM z PBC), kontrakty Python API / `ProblemIR` oraz kryteria walidacji dla tych pięciu brakujących podzespołów FullMaga, stanowiąc bezpośrednie rozszerzenie noty `1060-curvilinear-geometries-surface-normal-anisotropy-and-dmi.md`.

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

gdzie $\alpha_\parallel = \frac{2\lambda}{3}\frac{T}{T_c}$, $\alpha_\perp = \lambda\left(1 - \frac{T}{3T_c}\right)$ dla $T < T_c$ oraz $\alpha_\perp \equiv \alpha_\parallel$ dla $T \ge T_c$. W rezultacie czynnik $\alpha_\parallel - \alpha_\perp$ znika **tożsamościowo** powyżej i dokładnie na $T = T_c(\mathbf r)$, znosząc osobliwość $1/m^2$ przy $\mathbf m = \mathbf 0$ bez jakiegokolwiek sztucznego obcinania!

Aby usunąć klasyczne osobliwości $1/(T - T_c(\mathbf r))$ na przestrzennej izotermie $T_c(\mathbf r) = T$ obecne w wielomianowych wzorach Garanina, podłużne pole przywracające formułujemy z dokładnego potencjału molekularnego Brillouina–Landaua dla spinu $S$ ($S = 3/2$ dla $\mathrm{Cr}^{3+}$) i momentu atomowego $\mu_{\mathrm{at}} = g\mu_{\mathrm B} S$:

```{math}
:label: eq-vdw-llb-brillouin-field
\mathbf H_\parallel(\mathbf m, T, T_c(\mathbf r)) = \frac{k_{\mathrm B}}{\mu_0\,\mu_{\mathrm{at}}}
\left[T_c(\mathbf r) - \frac{S+1}{3S}\,T\,\frac{B_S^{-1}(m)}{m}\right]\mathbf m,
\qquad
\lim_{m\to 0} \frac{B_S^{-1}(m)}{m} = \frac{3S}{S+1} + \frac{9 S (2S^2 + 2S + 1)}{5(S+1)^3} m^2,
```

co daje gładką ($C^\infty$) w punkcie $T = T_c(\mathbf r)$ liniową podatność Curie–Weissa $\chi_\parallel = \frac{\mu_0 M_s^0 \mu_{\mathrm{at}}}{k_{\mathrm B}(T - T_c)}$ dla $T > T_c$ oraz dokładnie odtwarza równowagę $m_e = B_S\!\left(\frac{3S}{S+1}\frac{T_c}{T}m_e\right)$ poniżej $T_c$. W obecności fluktuacji termicznych FDT do równania LLB wchodzą niezależne białe szumy gaussowskie: addytywne pole poprzeczne $\mathbf H_{\mathrm{th},\perp}$ o wariancji proporcjonalnej do $(\alpha_\perp - \alpha_\parallel)$ oraz dryf/fluktuacja podłużna $\boldsymbol\zeta_\parallel$:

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

gdzie $\mathbf R' = \mathbf r - \mathbf r_{\mathrm{tip}}$ ($r' = \|\mathbf R'\|_2$). Postać analityczna eliminuje błąd różnic skończonych oraz daje niemonotoniczne maksimum kontrastu $\Delta\phi_{\mathrm{pp}}(T)$ powyżej $T_c^{\mathrm{bulk}} = 61\,\mathrm{K}$, gdy zanik ferromagnetycznego tła skrzydeł znosi ekranowanie strumienia wokół grzbietu zmarszczki, a człon $\mathbf H_{\mathrm{tip}}$ pozwala bezpośrednio zasymulować odwracanie polaryzacji słabej zmarszczki przez igłę w $293\,\mathrm{K}$.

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

1. **Warunek regularności powłoki:** grubość normalna musi spełniać $\frac{h}{2}\max(|\kappa_1|,|\kappa_2|) < 1$, w przeciwnym razie odwzorowanie $\mathbf r_0 + \xi\hat{\mathbf n}_0$ generuje samoprzecinające się czworościany i zostaje odrzucone w preflightcie geometrii.
2. **Skala ciągła vs atomistyczna:** międzywarstwowe oddziaływanie vdW o odstępie $d_{\mathrm{vdW}} = 6.85\,\text{\AA}$ w płatkach o grubości $h \ge 7\,\mathrm{nm}$ ($\ge 10$ warstw) jest przybliżane ciągłym tensorem $\mathbf A(\mathbf r)$ ($A_\parallel \gg A_\perp$). Monowarstwy ($h < 2\,\mathrm{nm}$) należy modelować jako pojedynczą warstwę bez składowej normalnej gradientu lub na siatce dwuwymiarowej.
3. **Granice Poziomu 4A (Callen–Callen + LLG):** poprawny do stanów równowagowych w ustalonej temperaturze $T$ z dala od bardzo szybkich procesów termicznych i bez dynamiki podłużnej; komórki/węzły o $M_s = 0$ nie mogą generować momentu LLG i zwracają dokładnie $\mathbf H_{\mathrm{eff}} = \mathbf 0, \partial_t\mathbf m = \mathbf 0$.
4. **Granice Poziomu 4B (LLB):** ważne dla $0 \le T < 2 T_c$ przy przybliżeniu pola średniego (Brillouin–Landau). Na izotermie $T = T_c(\mathbf r)$ zbieżność równowagowa zwalnia krytycznie, dlatego krok czasowy lub solver musi uwzględniać lokalną sztywność podłużną. Szablon 18-sąsiadowy FDM zachowuje bezwarunkową monotoniczność wyłącznie przy spełnieniu warunku dodatniości wag osiowych $A_{aa} \ge \sum_{b\neq a}|A_{ab}|\Delta_a/\Delta_b$.

(python-api)=
## 5. Docelowy kontrakt Python API i przykład etapowy

Wszystkie projektowane rozszerzenia wpinają się w kanoniczny przepływ stage-first FullMaga bez naruszania istniejącego DSL:

| Python API | Typ | Domyślnie | Jednostka SI | Walidacja | Znaczenie | Wsparcie backendów | Pole w `ProblemIR` |
|---|---|---|---|---|---|---|---|
| `fm.WrinkleShell.thickness` | `float` | `required` | $\mathrm{m}$ | `finite and > 0; h/2 * max(|kappa|) < 1` | stała grubość normalna powłoki | FEM CPU/GPU, FDM CPU/GPU (z T0+ PBC) | `geometry.entries[].thickness` |
| `Material.A_perp` | `float lub MaterialParameterField lub None` | `None` | $\mathrm{J\,m^{-1}}$ | `finite and >= 0; None oznacza izotropię A_perp = A` | składowa międzywarstwowa tensora $\mathbf A(\mathbf r)$ wzdłuż $\hat{\mathbf n}(\mathbf r)$ | FEM CPU/GPU (kwadratura P1 CSR), FDM CPU/GPU FP64 (18-sąs.) | `materials[].exchange_stiffness_perp` |
| `Material.Tc_field` | `float lub MaterialParameterField lub None` | `None` | $\mathrm{K}$ | `finite and > 0` | lokalna temperatura Curie $T_c(\mathbf r)$ (np. z mapy odkształcenia) | planowane: FEM/FDM CPU/GPU FP64 | `materials[].curie_temperature_field` |
| `study.thermodynamics.scaling` | `StrainThermodynamicLaw lub None` | `None` | $1$ | parametry $T_{c,0} > 0, \nu_{A,K,D} > 1$, skończona temperatura kąpieli $T \ge 0$ | przeskalowanie Callena–Callena + dopuszczenie $M_s(\mathbf r, T) \ge 0$ na poddomenie PM | planowane: FEM/FDM CPU/GPU FP64 | `thermodynamics` |
| `study.llb` | `LLBDynamics` | `None` | $1$ | temperature >= 0, spin_s > 0, lambda_damp > 0 | bezosobliwościowe ciągłe równanie LLB w $\mathbb R^3$ z polem Brillouina–Landaua | planowane: FEM/FDM CPU/GPU FP64 | `study.dynamics` (`kind: "llb"`) |
| `fm.analysis.compute_mfm_lift_scan` | `callable` | `lift_m=40e-9` | $\mathrm{m}$ | lift_m > 0, powierzchnia nad $z_{\mathrm{top}}$ | postprocesor dual-pass fazy MFM po zakrzywionej powierzchni z 1D/2D PBC | postprocessing FEM/FDM | poza IR (postprocessing) |

```python
# %% Study, PBC, and curved CGT vdW wrinkle geometry
import fullmag as fm

nm = 1.0e-9
study = fm.study("cgt_strained_wrinkle_pbc")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")
study.pbc(x=False, y=True, z=False, demag="open")

# %% Curvilinear normal-offset shell with local normal and spatial strain Tc(r)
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

body.Ms = 1.8e5
body.Aex = 1.5e-12
body.A_perp = 1.5e-13
body.Ku1 = 1.0e5
body.anisU = normal
body.Tc_field = fm.fields.function(tc_expr)
study.exchange()
study.demag(model="airbox", variant="robin")
study.interfacial_dmi(D=3.0e-4, interface_normal=normal)

# %% LLB stage at 100 K above bulk Tc = 61 K
study.llb(temperature=100.0, spin_s=1.5, lambda_damp=0.02)
study.stages.add_run(stage_id="equilibrate_100k", until=2.0e-10)
```

(problem-ir)=
## 6. Reprezentacja `ProblemIR` i normalizacja

Każdy wyżej wymieniony parametr schodzi kanonicznie do `ProblemIR`:
- `materials[].exchange_stiffness_perp` przechowuje wartość międzywarstwową $A_\perp$, a `materials[].a_perp_field` oraz `materials[].curie_temperature_field` przechowują rozpakowane pola węzłowe/komórkowe obok istniejących `dind_field` i `anisotropy_axis_field`.
- Walidacja `validate_material_fields` po włączeniu trybu termodynamicznego/LLB znosi warunek $M_s > 0$ na rzecz $M_s \ge 0$ (`allow_zero = true` w `Omega_PM`), zachowując ścisłą blokadę dla ujemnych wartości $M_s < 0$ i `NaN`/`Inf`.
- `study.dynamics` zyskuje wariant `"kind": "llb"` obok `"llg"`, zachowując parametry kąpieli termicznej oraz mikroskopowego spinu $S$ i momentu $\mu_{\mathrm{at}}$.

Kanoniczny zserializowany fragment `ProblemIR` odpowiadający powyższemu skryptowi:

```json
{
  "geometry": {
    "entries": [
      {
        "name": "cgt_wrinkle",
        "kind": "wrinkle_shell",
        "width": 6.0e-7,
        "period_y": 8.0e-8,
        "thickness": 2.5e-8,
        "profile_expr": "50e-9 * exp(-(x*x) / (2 * (175e-9)**2))"
      }
    ]
  },
  "materials": [
    {
      "name": "cgt_mat",
      "saturation_magnetisation": 180000.0,
      "exchange_stiffness": 1.5e-12,
      "exchange_stiffness_perp": 1.5e-13,
      "uniaxial_anisotropy": 100000.0,
      "curie_temperature": 61.0
    }
  ],
  "pbc": {
    "axes": ["open", "periodic", "open"],
    "demag": "open"
  },
  "study": {
    "kind": "time_evolution",
    "dynamics": {
      "kind": "llb",
      "temperature_k": 100.0,
      "spin_s": 1.5,
      "lambda_damp": 0.02
    }
  }
}
```

(round-trip-and-failure-semantics)=
## 7. Semantyka round-trip i reguły odrzuceń

- **Requested intent (żądana intencja):** `ProblemIR` przechowuje niezmodyfikowane żądanie użytkownika (`WrinkleShell`, `A_perp`, `Tc_field`, `thermodynamics`, `llb`, `pbc`), nawet jeśli wybrany tor wykonawczy go nie wspiera.
- **Resolved execution (rozwiązane wykonanie):** planner rejestruje w proweniencji dokładnie wybrany operator wymiany (`isotropic` vs `vdw_tensor_csr` / `vdw_18neighbor`), zastosowany model termodynamiczny (`none`, `callen_callen_pm_mask`, `llb_brillouin_landau`), maskę aktywnych stopni ferromagnetycznych oraz spełnienie warunku monotoniczności szablonu FDM.
- **Validation errors (błędy walidacji):** ujemne lub nieskończone $A_\perp, T_c, T$, osobliwość ogniskowa powłoki ($\frac{h}{2}\max|\kappa| \ge 1$), naruszenie periodyczności na parach ścian brzegowych przy włączonym PBC oraz użycie Poziomu 4A bez flagi akceptującej $M_s = 0$ podlegają twardemu odrzuceniu przed startem solvera.
- **Unsupported combinations (kombinacje nieobsługiwane):** na bazowym kodzie `master` (`31e530509`) przed wdrożeniem planu `A_perp`, `Tc_field`, `llb`, `dind_field` na FDM oraz `boundary_correction` z PBC w FDM są odrzucane fail-closed bez cichej zamiany na model izotropowy czy fallbacku GPU→CPU.

(discrete-realization)=
## 8. Dyskretyzacja i realizacja w czterech torach solvera

| Solver | Urządzenie | Stan docelowy / obecny | Dyskretyzacja anizotropowego $A_{\parallel,\perp}$, $\mathbf d(\mathbf r)$, termodynamiki i PBC | Granice i wymagania |
|---|---|---|---|---|
| `FDM` | `CPU` | planowany kontrakt (`planned`) | Zachowawczy 18-sąsiadowy operator dywergencyjny dla $\mathbf A(\mathbf r)$ (6 osiowych + 12 przekątnych ściennych) ze szwami PBC i cut-cell `T0+`; krzywoliniowe DMI Bond-Moriya ze zmiennym $D(\mathbf r)$; skokowa lub ciągła dynamika LLB FP64 z `truncated_images`. | Wymaga odblokowania szwów PBC w `boundary_geometry.rs` oraz diagnostyki warunku monotoniczności dla stromych zboczy. |
| `FDM` | `GPU` | planowany kontrakt (`planned`) | Powyższy operator 18-sąsiadowy + Bond-Moriya z `D_field` w FP64 SoA (`cuda` FP64), usunięcie blokady `dmi_variable_exchange` i kernele LLB bez rzutowania na $S^2$. | Wymuszone FP64 (`FP32` dla heterogenicznego $A, D$, LLB i PBC odrzucane fail-closed). |
| `FEM` | `CPU` | planowany kontrakt (`planned`) | Montaż jednej macierzy rzadkiej $P_1$ $(K_A)_{ij} = \sum_e V_e \mathbf g_{e,i}^\top \mathbf A_e \mathbf g_{e,j}$ (bezwarunkowo SPD/PSD na dowolnych zboczach!); kwadratura CSR DMI z węzłowym `Dind_field`; 1D Robin / 2D Neumann+pin PBC; solver LLB na MFEM. | Zachowuje bezwarunkową monotoniczność i brak efektów schodkowych na dowolnie zakrzywionych powłokach `tet4`. |
| `FEM` | `GPU` | planowany kontrakt (`planned`) | Identyczny montaż macierzy $K_A$ i wektorów krawędzi CSR $\mathbf d_{ij}$ na hoście + niezmienione kernele SpMV CUDA (`exchange` i `dmi`); periodyczne `cuDSS` / `hypre_krylov`; fuzjowany krok CUDA RK23/Heun dla LLB. | Wymuszone FP64 i `tet4` pod PBC (`pure_prism_p2` z PBC odrzucane fail-closed). |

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

Wszystkie projektowane rozszerzenia opierają się na istniejących granicach modułów repozytorium Fullmag oraz prototypowych implementacjach referencyjnych w [`scripts/test_strained_vdw_wrinkle_physics_analytics.py`](../../scripts/test_strained_vdw_wrinkle_physics_analytics.py). Szczegółowa kolejność zadań znajduje się w planie [`2026-12-16-strained-vdw-curvilinear-wrinkle-implementation-plan.md`](../superpowers/plans/2026-12-16-strained-vdw-curvilinear-wrinkle-implementation-plan.md).

(validation)=
## 10. Strategia weryfikacji i wyrocznie

1. **Testy symboliczno-analityczne (`pytest scripts/test_strained_vdw_wrinkle_physics_analytics.py`):**
   - dokładny dowód `SymPy` jakobianu $\det\mathbf J(\xi) = \sqrt{g}(1 - 2H\xi + K\xi^2)$ dla ogólnej powłoki Monge’a i kalibracja odkształceń $1.3\%\text{–}2.3\%$ dla CGT ($h = 25\,\mathrm{nm}$),
   - dowód symetrii, dodatniej półokreśloności, zerowania na stanie jednorodnym i zgodności gradientu ($< 10^{-9}$) dla `FEM` $K_A$ i `FDM` 18-sąsiadowego (w tym test nachylonego pod $45^\circ$ grzbietu z $A_\parallel = 10 A_\perp$, w którym naiwny 6-sąsiadowy szablon zawyża energię $> 400\%$),
   - test różnic centralnych dla jednocześnie zmiennych $D(\mathbf r)$ i $\hat{\mathbf n}(\mathbf r)$ oraz zgodność z $\mathbf m\times\nabla\times\mathbf d$,
   - bezosobliwościowe wygaszenie pól w granicy $\tau \to 1^-$ i poprawne wygaszanie $M_s = 0$ na skrzydłach paramagnetycznych,
   - dowód `SymPy` kasowania $1/m^2$ w LLB dla $T \ge T_c$, stabilności numerycznej dokładnie na $T_c(x) = T$ i dokładnego prawa Curie–Weissa $\chi_\parallel \propto (T - T_c)^{-1}$ ($< 0.1\%$),
   - zgodność analitycznych pochodnych $\partial_z H_z, \partial_z^2 H_z$ z różnicami centralnymi ($< 10^{-7}$) oraz odtworzenie niemonotonicznego maksimum kontrastu fazy MFM powyżej $T_c^{\mathrm{bulk}} = 61\,\mathrm{K}$.
2. **Testy docelowe w kontenerze `just docker-dev`:** po implementacji zadań `Task 1–8` pełna kwalifikacja parytetu 4 ścieżek oraz porównanie przeciwko krzywym temperaturowym z pracy O’Neill *et al.*

(limitations)=
## 11. Znane ograniczenia i prace odroczone

- W aktualnej rewizji bazowej (`31e530509`) powyższe pięć rozszerzeń ma status `planned_contract` i zostało zweryfikowane w skali prototypów analityczno-numerycznych (`SymPy`/`NumPy`); produkcyjne kernele C++/CUDA/Rust wymagają realizacji zadań `Task 1–8`.
- Dwustronne samouzgodnione sprzężenie mechanicznego wyboczenia powłok (elementy powłokowe / bifurkacja nieliniowa) z dynamiczną zmianą $T_c(\boldsymbol\varepsilon(t))$ pozostaje poza zakresem pierwszej fazy — odkształcenia zadawane są statycznie z kinematyki powłokowej lub importu COMSOL.
- Pełna atomistyczna dynamika dyskretnych $36$ warstw vdW wzdłuż grubości z fluktuacjami krytycznymi poza przybliżeniem pola średniego (wykładnik krytyczny $\beta \approx 0.325\text{–}0.367$ vs MFA $\beta = 0.5$) może zostać uwzględniona fenomenologicznie poprzez kalibrację $m_e(\tau)$ Kuz’mina.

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
| Bezosobliwościowe LLB Brillouina–Landaua | `scripts/test_strained_vdw_wrinkle_physics_analytics.py` | `brillouin_landau_llb_rhs_and_equilibrium` | weryfikacja kasowania $1/m^2$, ciągłości przez $T_c(\mathbf r)$ i prawa Curie–Weissa | LLB weryfikacja | `verified_analytical_and_numerical_test` |
| Okresowe dual-pass MFM po topografii | `scripts/test_strained_vdw_wrinkle_physics_analytics.py` | `compute_periodic_terrain_following_mfm_phase` | analityczne pochodne pola i odtworzenie maksimum kontrastu powyżej $61\,\mathrm{K}$ | MFM weryfikacja | `verified_analytical_and_numerical_test` |
| Istniejące prymitywy falowodów w DSL | `packages/fullmag-py/src/fullmag/model/geometry.py` | `class SinWaveguide` | bazowy kształt falowodu sinusoidalnego (punkt wyjścia dla `WrinkleShell`) | wspólny | `implemented_source_test` |
| Istniejący term wymiany w DSL | `packages/fullmag-py/src/fullmag/model/energy.py` | `class Exchange` | obecna izotropowa wymiana skalarna w `ProblemIR` | wspólny | `implemented_source_test` |
| Istniejący term szumu termicznego | `packages/fullmag-py/src/fullmag/model/energy.py` | `class ThermalNoise` | stochastyczne LLG Browna o stałym $|\mathbf m|=1$ | wspólny | `implemented_source_test` |
| Periodyczne parowanie powierzchni Gmsh OCC | `packages/fullmag-py/src/fullmag/meshing/_gmsh_occ.py` | `_configure_axis_periodic_surfaces` | obecne parowanie płaskich krawędzi periodycznych dla FEM `tet4` | FEM | `implemented_source_test` |
| Walidator pól materiałowych FEM | `backends/fem/core/fem_material_fields.cpp` | `validate_material_fields` | obecna walidacja długości i dodatniości $M_s$, wymagająca rozszerzenia na $M_s \ge 0$ | FEM CPU/GPU | `implemented_source_test` |
| Asembler operatora wymiany MFEM | `backends/fem/cpu/mfem/interactions/exchange_operator.cpp` | `initialize_exchange_operator_mfem` | docelowe miejsce montażu macierzy $K_A$ dla $A_\parallel, A_\perp$ | FEM CPU/GPU | `implemented_source_test` |
| Eksport `demag_phi` i `H_demag` w airboxie | `backends/fem/cpu/mfem/runtime/state_io.cpp` | `copy_demag_phi_observable_f64` | eksport zewnętrznego pola rozproszonego z airboxa FEM pod postprocessing MFM | FEM CPU/GPU | `implemented_source_test` |
| Walidator niejednorodności na FDM CUDA | `crates/fullmag-ir/src/plan.rs` | `cuda_heterogeneous_material_error` | bramka blokująca m.in. `dmi_variable_exchange`, do zdjęcia dla FP64 | FDM GPU | `implemented_source_test` |
| Lista pól przestrzennych FDM | `crates/fullmag-plan/src/fdm.rs` | `fdm_spatial_material_field_names` | wykaz odrzucanych pól (w tym `dind_field`) | FDM CPU/GPU | `implemented_source_test` |
| Specyfikacja Python API i IR rozszerzeń | `docs/physics/1070-strained-vdw-curvilinear-shells-thermodynamics-llb-and-mfm.md` | `DOC-ANCHOR:python-api` | kanoniczny kontrakt docelowego DSL i mapowania do `ProblemIR` | wspólny | `planned_contract` |
