---
title: Curvilinear geometries
status: implemented
doc_kind: reference
audience: user
owner: fullmag-public-docs
last_updated: 2026-12-16
reviewed_revision: 19446343fca8be8ed3a5144fbb5f24b2c0e4df53
source_of_truth: docs/physics/1060-curvilinear-geometries-surface-normal-anisotropy-and-dmi.md
---

(public-docs-physics-curvilinear-geometries)=
# Curvilinear geometries: surface-normal anisotropy and interfacial DMI

(curvilinear-problem-statement)=
## Problem statement

In a planar thin film, the easy axis of perpendicular magnetic anisotropy (PMA) and the direction that breaks inversion symmetry at the interface often follow the film normal. Here the laboratory $+\hat{\mathbf z}$ axis represents that normal. On three-dimensional curved shells—spherical caps,
hollow spheres, cylindrical nanotubes, domes, tori, sinusoidal or arched waveguides
(`fm.SinWaveguide`, `fm.ArchWaveguide`), and imported CAD/STL shells—the local crystallographic
and interfacial symmetry frame rotates continuously with position $\mathbf r \in \Omega_m$ along
the unit surface normal $\hat{\mathbf n}(\mathbf r) \in S^2$.

Freezing $\mathbf u = +\hat{\mathbf z}$ or $\hat{\mathbf n} = +\hat{\mathbf z}$ on a curved shell
produces qualitatively wrong physics:

1. **Loss and distortion of surface-normal PMA.** On a thin spherical shell magnetized in a radial
   hedgehog state ($\mathbf m = \pm\hat{\mathbf e}_r$), replacing the local radial easy axis
   $\mathbf u(\mathbf r) = \hat{\mathbf e}_r$ with fixed $+\hat{\mathbf z}$ evaluates to the
   spherical averages $\langle(\mathbf m\cdot\hat{\mathbf z})^2\rangle_{S^2} = 1/3$ and
   $\langle(\mathbf m\cdot\hat{\mathbf z})^4\rangle_{S^2} = 1/5$. For a Co-like shell
   ($K_{u1} = 0.45\,\mathrm{MJ\,m^{-3}}$, $K_{u2} = 0.05\,\mathrm{MJ\,m^{-3}}$), **$68.0\%$**
   of the PMA energy is lost and artificial polar/equatorial symmetry breaking replaces uniform
   surface-normal anisotropy.
2. **Cancellation of interfacial Dzyaloshinskii–Moriya interaction (iDMI).** For the same radial
   hedgehog on a spherical shell of radius $R$ and thickness $h \ll R$, local $C_{nv}$ interfacial
   DMI with $\mathbf d(\mathbf r) = D\,\hat{\mathbf e}_r(\mathbf r)$ yields a finite chiral
   selection energy $E_{\mathrm i} = +8\pi R h D$, whereas a fixed $+\hat{\mathbf z}$ model
   cancels identically between northern and southern hemispheres ($E_{\mathrm i}^{(z)} = 0$). On an
   open $90^\circ$ circular arc ($R = 40\,\mathrm{nm}$, $h = 4\,\mathrm{nm}$), freezing the axis
   at the apex direction $+\hat{\mathbf e}_x$ introduces an RMS equilibrium orientation error of
   **$0.435\,\mathrm{rad}$ ($24.91^\circ$)**.
3. **Avoidance of double counting in 3D Cartesian exchange.** In thin-shell curvilinear
   micromagnetics (Gaididei, Kravchuk & Sheka 2014; Sheka, Kravchuk & Gaididei 2015; Streubel
   *et al.* 2016), projecting isotropic Heisenberg exchange into the moving Darboux triad
   $(\hat{\mathbf e}_1, \hat{\mathbf e}_2, \hat{\mathbf n})$ produces two geometric effective
   interactions: **curvature-induced anisotropy** and **curvature-induced geometric DMI**. Because
   all four FullMag execution lanes (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`) evolve
   $\mathbf m(\mathbf r) = (m_x, m_y, m_z)^{\mathsf T}$ in global Cartesian $\mathbb R^3$, the 3D
   Cartesian exchange energy $A|\nabla\mathbf m|^2$ **already embeds both geometric curvature
   effects exactly** with no polar coordinate singularities. Only spin–orbit-coupled material
   interactions (anisotropy and interfacial DMI) require a spatially rotating local normal
   $\hat{\mathbf n}(\mathbf r)$.
4. **Elimination of variational and discrete solver pitfalls when $\nabla\hat{\mathbf n}\neq\mathbf 0$.**
   FullMag enforces the microscopic Fert–Levy Lifshitz density (Form A) and strictly self-adjoint
   discretizations across both FDM and FEM, eliminating three failure modes found across existing
   curvilinear micromagnetic tools:
   - *Weingarten shape-anisotropy contamination (Form B):* placing a spatially varying
     $\hat{\mathbf n}(\mathbf r)$ inside the derivative $\mathbf m\cdot\nabla(\mathbf m\cdot\hat{\mathbf n})$
     injects a spurious odd-in-$D$ quadratic anisotropy $-D\,\mathbf m\cdot(\mathbf W\mathbf m)$
     that creates unphysical torque on uniform states ($\nabla\mathbf m \equiv \mathbf 0$) and
     cancels nanotube vortex iDMI;
   - *Harmonic-mean bond singularities:* component-wise harmonic averaging
     $2 d_i d_j / (d_i + d_j)$ on Cartesian FDM bonds diverges to $\pm\infty$ wherever
     $n_x, n_y,$ or $n_z$ crosses zero on a curved shell;
   - *Broken self-adjointness and missing $\nabla\times\mathbf d$:* naive frozen-normal finite
     differences omit the curl term $\mathbf m\times(\nabla\times\mathbf d)$, breaking energy
     conservation in undamped LLG dynamics and gradient consistency in relaxation.

```{figure} /_static/diagrams/curvilinear-darboux-frame-and-spherical-shell.svg
:alt: Three-panel physics diagram showing (a) the moving orthonormal Darboux triad (e_1, e_2, n_hat) on a curved spherical magnetic shell of radius R and thickness h, (b) normalized exchange, uniaxial PMA, and interfacial DMI energies on a spherical shell radial hedgehog comparing exact analytical integrals, curvilinear FEM CSR, and the broken flat +z model (-68.0% PMA loss and 100% iDMI cancellation), and (c) canonical Lifshitz Form A (zero energy on uniform m) versus spurious Form B Weingarten anisotropy.
:width: 100%
:name: fig-curvilinear-darboux-frame-and-spherical-shell
:figclass: fm-physics-figure

Curvilinear micromagnetic formulation and variational safeguards: **(a)** moving Darboux triad $(\hat{\mathbf e}_1, \hat{\mathbf e}_2, \hat{\mathbf n}(\mathbf r))$ on a spherical magnetic shell of radius $R$ and thickness $h$, contrasting the local surface normal $\hat{\mathbf n}(\mathbf r)$ against a fixed laboratory $+\hat{\mathbf z}$ vector; **(b)** normalized energies $E/E_{\mathrm{exact}}$ for a spherical radial hedgehog ($\mathbf m = +\hat{\mathbf e}_r$, $R = 30\,\mathrm{nm}$, $h = 1.5\,\mathrm{nm}$), confirming $<1.5\%$ agreement of FullMag curvilinear FEM CSR versus $-68.0\%$ PMA loss and $100\%$ iDMI cancellation under a flat $+\hat{\mathbf z}$ axis; **(c)** energy density on a uniform state $\mathbf m = \hat{\mathbf e}_x$ ($\nabla\mathbf m \equiv \mathbf 0$) on a cylinder of radius $R$, contrasting exact zero under canonical Lifshitz Form A against the spurious Weingarten anisotropy $-D\sin^2\varphi/R$ of Form B (Gaididei *et al.* 2014; Kravchuk *et al.* 2016; Streubel *et al.* 2016).
```

(curvilinear-governing-equations)=
## Governing equations and variational calculus

### Separation of geometric exchange curvature from spin–orbit material frames

Let $\Omega_m \subset \mathbb R^3$ denote the three-dimensional magnetic domain with reduced unit
magnetization $\mathbf m : \Omega_m \to S^2$, $|\mathbf m| = 1$, and physical magnetization
$\mathbf M(\mathbf r) = M_s(\mathbf r)\mathbf m(\mathbf r)$. Isotropic Heisenberg exchange in
global Cartesian coordinates is

```{math}
:label: eq-pub-curv-3d-exchange
E_{\mathrm{ex}}[\mathbf m]
= \int_{\Omega_m} A(\mathbf r)\sum_{a\in\{x,y,z\}} |\nabla m_a|^2\,\mathrm dV.
```

The integrand sums the squared spatial gradients of the three Cartesian magnetization components. The exchange stiffness $A$ weights the cost of a change in direction.

For a thin curved shell with midsurface $\mathcal S$, thickness $h \ll R_{\min}$, and orthonormal
Darboux frame $\{\hat{\mathbf e}_1(\mathbf r), \hat{\mathbf e}_2(\mathbf r), \hat{\mathbf n}(\mathbf r)\}$
($\hat{\mathbf n} = \hat{\mathbf e}_1 \times \hat{\mathbf e}_2$), expanding
$\mathbf m = m_1\hat{\mathbf e}_1 + m_2\hat{\mathbf e}_2 + m_n\hat{\mathbf n}$ with
$\partial_n\mathbf m = \mathbf 0$ transforms Eq. {eq}`eq-pub-curv-3d-exchange` identically into the
Gaididei–Kravchuk–Sheka curvilinear exchange functional. On a cylindrical shell of local radius
$\rho$ in the basis $(\hat{\mathbf e}_\rho, \hat{\mathbf e}_\varphi, \hat{\mathbf e}_z)$, this
algebraic identity reads

```{math}
:label: eq-pub-curv-exchange-darboux-cylinder
\sum_{a\in\{x,y,z\}} |\nabla m_a|^2
= (\partial_z m_\rho)^2 + (\partial_z m_\varphi)^2 + (\partial_z m_z)^2
+ \frac{(\partial_\varphi m_\rho)^2 + (\partial_\varphi m_\varphi)^2 + (\partial_\varphi m_z)^2}{\rho^2}
+ \frac{m_\rho^2 + m_\varphi^2}{\rho^2}
+ \frac{2(m_\rho\partial_\varphi m_\varphi - m_\varphi\partial_\varphi m_\rho)}{\rho^2}.
```

The first two groups describe gradients of the components in the moving cylindrical frame. Differentiating the frame adds the last two terms, which favour axial alignment and select a sense of rotation. The Cartesian expression already includes them.

The penultimate term $\rho^{-2}(m_\rho^2 + m_\varphi^2) = \rho^{-2}(1 - m_z^2)$ is the
curvature-induced easy-axis exchange anisotropy favoring the cylinder axis $\hat{\mathbf e}_z$, and
the final term $2\rho^{-2}(m_\rho\partial_\varphi m_\varphi - m_\varphi\partial_\varphi m_\rho)$ is
the curvature-induced geometric Lifshitz invariant. Because Eq. {eq}`eq-pub-curv-3d-exchange`
already contains both terms identically in 3D Cartesian space, **no extra curvature terms are added
to FullMag's 3D exchange operators**.

### Curvilinear uniaxial and interfacial surface-normal anisotropy

For a spatially varying unit anisotropy axis $\mathbf u(\mathbf r) \in S^2$
($\|\mathbf u(\mathbf r)\| = 1$; for surface-normal PMA, $\mathbf u(\mathbf r) = \hat{\mathbf n}(\mathbf r)$),
the volumetric uniaxial anisotropy energy in FullMag's cosine convention and its effective field are

```{math}
:label: eq-pub-curv-uniaxial-energy
E_{\mathrm{uni}}[\mathbf m]
= \int_{\Omega_m} \left[
-K_{u1}(\mathbf r)\,\bigl(\mathbf m(\mathbf r)\cdot\mathbf u(\mathbf r)\bigr)^2
-K_{u2}(\mathbf r)\,\bigl(\mathbf m(\mathbf r)\cdot\mathbf u(\mathbf r)\bigr)^4
\right]\mathrm dV,
```

The quadratic and quartic terms depend on the angle between the magnetization and the local easy axis. For positive coefficients, alignment lowers the energy.

```{math}
:label: eq-pub-curv-uniaxial-field
\mathbf H_{\mathrm{uni}}(\mathbf r)
= \frac{2 K_{u1}(\mathbf r)\,\bigl(\mathbf m\cdot\mathbf u(\mathbf r)\bigr)
+ 4 K_{u2}(\mathbf r)\,\bigl(\mathbf m\cdot\mathbf u(\mathbf r)\bigr)^3}
{\mu_0 M_s(\mathbf r)}\,\mathbf u(\mathbf r).
```

The field points along the local easy axis. Its magnitude follows from the derivative of the quadratic and quartic energy terms.

For purely interfacial anisotropy (Néel iPMA / VCMA) concentrated on a curved surface
$\Gamma_{\mathrm{int}} \subset \partial\Omega_m$ with outward geometric normal
$\hat{\mathbf n}_\Gamma(\mathbf r)$ and surface anisotropy density $K_i(\mathbf r)$ in
$\mathrm{J\,m^{-2}}$, the surface energy is

```{math}
:label: eq-pub-curv-surface-ipma-energy
E_{\mathrm{iPMA}}[\mathbf m]
= -\int_{\Gamma_{\mathrm{int}}} K_i(\mathbf r)\,
\bigl(\mathbf m(\mathbf r)\cdot\hat{\mathbf n}_\Gamma(\mathbf r)\bigr)^2\,\mathrm dS.
```

The surface integral uses an energy per area, $K_i$. The normal here is the geometric normal to the interface.

### Curvilinear interfacial DMI ($C_{nv}$): canonical Form A vs. spurious Form B

In the microscopic Fert–Levy three-site model on a curved interface, the Moriya vector on the bond
between neighboring spins at $\mathbf r_i$ and $\mathbf r_j = \mathbf r_i + \delta\mathbf r_{ij}$
lies orthogonal to both the bond and the local interface normal:
$\mathbf D_{ij}^{\mathrm{atom}} \propto \delta\mathbf r_{ij} \times \hat{\mathbf n}_{ij}$. The
microscopic sum $\sum_{\langle i,j\rangle} \mathbf D_{ij}^{\mathrm{atom}}\cdot(\mathbf S_j \times \mathbf S_i)$
vanishes identically for any globally uniform state $\mathbf m(\mathbf r) = \mathbf m_0 = \mathrm{const}$
($\nabla\mathbf m \equiv \mathbf 0$). Defining the local interfacial DMI vector field

```{math}
:label: eq-pub-curv-dmi-vector-def
\mathbf d(\mathbf r) = D(\mathbf r)\,\hat{\mathbf n}(\mathbf r),
```

The vector $\mathbf d$ combines the local DMI strength $D$ with the direction that breaks inversion symmetry at the interface.

the continuum limit uniquely selects **canonical Lifshitz Form A**:

```{math}
:label: eq-pub-curv-idmi-lifshitz-energy
E_{\mathrm i}[\mathbf m]
= \int_{\Omega_m} w_{\mathrm i}(\mathbf m, \nabla\mathbf m; \mathbf d)\,\mathrm dV,
\qquad
w_{\mathrm i}(\mathbf m, \nabla\mathbf m; \mathbf d)
= \mathbf d(\mathbf r)\cdot\Bigl[
\mathbf m(\nabla\cdot\mathbf m) - (\mathbf m\cdot\nabla)\mathbf m
\Bigr].
```

The Lifshitz combination contains derivatives of $\mathbf m$ alone. It vanishes when magnetization is uniform in the laboratory frame, even when $\mathbf d$ varies.

In planar films ($\nabla\hat{\mathbf n} \equiv \mathbf 0$), literature frequently writes the
equivalent planar shorthand
$w_{\mathrm i}^{(B)} = D[(\mathbf m\cdot\hat{\mathbf n})(\nabla\cdot\mathbf m) - \mathbf m\cdot\nabla(\mathbf m\cdot\hat{\mathbf n})]$.
When $\hat{\mathbf n}(\mathbf r)$ varies in space, however, the product rule yields a non-zero
difference proportional to the Weingarten shape operator $\mathbf W = \nabla_{\mathcal S}\hat{\mathbf n}$:

```{math}
:label: eq-pub-curv-form-b-spurious-anisotropy
w_{\mathrm i}^{(B)}(\mathbf r) - w_{\mathrm i}(\mathbf r)
= -D(\mathbf r)\,\mathbf m\cdot\bigl[(\mathbf m\cdot\nabla)\hat{\mathbf n}(\mathbf r)\bigr].
```

The product rule produces the extra term when the normal varies. It depends on the shape of the surface and can change the energy of a uniform magnetization.

On a sphere of radius $R$ ($\hat{\mathbf n} = \hat{\mathbf e}_r$), this artifact equals
$-(D/R)(1 - m_r^2)$—an unphysical easy-surface/easy-normal anisotropy that flips sign under
chirality reversal $D \to -D$, yields non-zero energy $-D/(2R)$ on a uniform state
$\mathbf m = \hat{\mathbf e}_x$ on a cylinder, and falsely cancels the physical $+D/R$ chiral
energy of an azimuthal nanotube vortex $\mathbf m = \hat{\mathbf e}_\varphi$. **FullMag exclusively
implements Form A, Eq. {eq}`eq-pub-curv-idmi-lifshitz-energy`, across all four solver lanes.**

### Exact first variation, curl term $\nabla\times\mathbf d$, and curved natural boundary law

The exact first variation of Eq. {eq}`eq-pub-curv-idmi-lifshitz-energy` along an admissible test
field $\mathbf v$ (assembled directly by FullMag's FEM quadrature without integration by parts) is

```{math}
:label: eq-pub-curv-idmi-first-variation
\delta E_{\mathrm i}[\mathbf m; \mathbf v]
= \int_{\Omega_m} \Bigl\{
\bigl[\mathbf d(\mathbf r)\,(\nabla\cdot\mathbf m)
- (\nabla\mathbf m)^{\mathsf T}\mathbf d(\mathbf r)\bigr]\cdot\mathbf v
+ \bigl[(\mathbf m\cdot\mathbf d(\mathbf r))\,I
- \mathbf d(\mathbf r)\otimes\mathbf m\bigr] : \nabla\mathbf v
\Bigr\}\,\mathrm dV,
```

The first term multiplies the test field $\mathbf v$ and the second multiplies its gradient. This weak form is useful when assembling the energy derivative on finite elements.

The gradient convention is $(\nabla\mathbf m)_{ab}=\partial_b m_a$ and $A:B=\sum_{a,b}A_{ab}B_{ab}$.

Integrating the second term by parts gives the following identity

```{math}
:label: eq-pub-curv-idmi-ibp
\delta E_{\mathrm i}[\mathbf m; \mathbf v]
= \int_{\Omega_m} \Bigl\{
2\bigl[\mathbf d(\nabla\cdot\mathbf m) - (\nabla\mathbf m)^{\mathsf T}\mathbf d\bigr]
- \mathbf m\times(\nabla\times\mathbf d)
\Bigr\}\cdot\mathbf v\,\mathrm dV
+ \int_{\partial\Omega_m} \Bigl[(\mathbf d\times\boldsymbol\nu)\times\mathbf m\Bigr]\cdot\mathbf v\,\mathrm dS.
```

Integration by parts separates the volume contribution from the boundary contribution. The curl of $\mathbf d$ appears in the volume term when the DMI vector varies.

Two fundamental laws follow immediately from Eq. {eq}`eq-pub-curv-idmi-ibp`:

1. **Strong-form effective field** $\mathbf H_{\mathrm i} = -(\mu_0 M_s)^{-1}\delta E_{\mathrm i}/\delta\mathbf m$:

```{math}
:label: eq-pub-curv-idmi-strong-field
\mathbf H_{\mathrm i}(\mathbf r)
= \frac{2}{\mu_0 M_s(\mathbf r)}\Bigl[
(\nabla\mathbf m)^{\mathsf T}\mathbf d(\mathbf r)
- (\nabla\cdot\mathbf m)\,\mathbf d(\mathbf r)
\Bigr]
+ \frac{1}{\mu_0 M_s(\mathbf r)}\,
\mathbf m(\mathbf r)\times\bigl(\nabla\times\mathbf d(\mathbf r)\bigr).
```

The first term depends on magnetization gradients. The second accounts for spatial variation of $\mathbf d$ and vanishes when its curl is zero.

   Since $\nabla\times\mathbf d = (\nabla D)\times\hat{\mathbf n} + D(\nabla\times\hat{\mathbf n})$,
   the curl term vanishes identically for uniform $D$ on an equidistant signed-distance shell
   ($\hat{\mathbf n} = \nabla\Phi \implies \nabla\times\hat{\mathbf n} \equiv \mathbf 0$), whereas
   whenever $D(\mathbf r)$ varies tangentially ($\nabla_\parallel D \neq \mathbf 0$, generalizing
   Mulkers *et al.* 2017 to curved manifolds) or $\hat{\mathbf n}(\mathbf r)$ carries geometric
   twist ($\nabla\times\hat{\mathbf n} \neq \mathbf 0$), the curl term is strictly required for
   operator self-adjointness and LLG energy conservation.

2. **Curved natural Rohart–Thiaville boundary condition** on $\partial\Omega_m$ (combined with
   exchange Eq. {eq}`eq-pub-curv-3d-exchange`, carefully distinguishing the **interface symmetry
   normal $\hat{\mathbf n}(\mathbf r)$** from the **outward geometric boundary normal $\boldsymbol\nu(\mathbf r)$**):

```{math}
:label: eq-pub-curv-idmi-natural-bc
2 A(\mathbf r)\,\partial_{\boldsymbol\nu}\mathbf m
+ \bigl(\mathbf d(\mathbf r)\times\boldsymbol\nu(\mathbf r)\bigr)\times\mathbf m
= \mathbf 0
\qquad \text{on }\partial\Omega_m.
```

The exchange gradient and DMI contribution balance at a free boundary. The outward boundary normal $\boldsymbol\nu$ may differ from the interface symmetry direction in $\mathbf d$.

   On the top and bottom shell faces where $\boldsymbol\nu = \pm\hat{\mathbf n}$,
   $\mathbf d\times\boldsymbol\nu = \mathbf 0$ so Eq. {eq}`eq-pub-curv-idmi-natural-bc` reduces to
   homogeneous Neumann ($\partial_{\boldsymbol\nu}\mathbf m = \mathbf 0$). On open lateral edges or
   truncated end-caps where $\boldsymbol\nu \perp \hat{\mathbf n}$, $\mathbf d\times\boldsymbol\nu$
   points tangent to the edge and enforces the chiral boundary twist.

### Closed-form analytical validation oracles

1. **Spherical shell radial hedgehog ($\mathbf m = \pm\hat{\mathbf e}_r$):** on a hollow sphere
   $r \in [R - h/2, R + h/2]$ with volume
   $V_{\mathrm{shell}} = \frac{4\pi}{3}\bigl[(R+h/2)^3 - (R-h/2)^3\bigr]$ and
   $\mathbf u = \hat{\mathbf n} = \hat{\mathbf e}_r$,

```{math}
:label: eq-pub-curv-sphere-hedgehog-energies
E_{\mathrm{ex}}(\pm\hat{\mathbf e}_r) = 8\pi A h,
\qquad
E_{\mathrm{uni}}(\pm\hat{\mathbf e}_r) = -(K_{u1} + K_{u2})\,V_{\mathrm{shell}},
\qquad
E_{\mathrm i}(\pm\hat{\mathbf e}_r) = 8\pi R h D.
```

Both signs of the radial state give the same energies. The exchange term scales with shell thickness $h$, the anisotropy with shell volume, and the DMI term with $Rh$.

2. **Cylindrical nanotube spin-wave non-reciprocity:** on an axially magnetized nanotube
   ($\mathbf m_0 = +\hat{\mathbf e}_z$, radius $R$, axial field $H_{0,z}$, radial PMA $K_{u1}$ with
   $\mathbf u = \hat{\mathbf e}_\rho$, radial iDMI $\mathbf d = D\hat{\mathbf e}_\rho$), linearized
   LLG modes $\propto \exp[i(m_{\mathrm{az}}\varphi + k_z z - \omega t)]$ satisfy (Otálora *et al.*
   2016; Gallardo *et al.* 2022; Mimica-Figari *et al.* 2025):

```{math}
:label: eq-pub-curv-nanotube-dispersion-splitting
\omega(m_{\mathrm{az}}, k_z)
= \frac{\gamma_0}{\mu_0 M_s}\left[
\sqrt{h_\rho h_\varphi}
- m_{\mathrm{az}}\left(\frac{4 A}{R^2} + \frac{2 D}{R}\right)
\right],
\qquad
\Delta\omega(m_{\mathrm{az}})
= \omega(-m_{\mathrm{az}}, k_z) - \omega(+m_{\mathrm{az}}, k_z)
= \frac{2\gamma_0 m_{\mathrm{az}}}{\mu_0 M_s}\left(\frac{4 A}{R^2} + \frac{2 D}{R}\right),
```

The square-root term gives the part even in the azimuthal mode index. The term proportional to $m_{\mathrm{az}}$ changes sign, so opposite azimuthal modes have different frequencies.

   The two stiffness terms in the dispersion are defined by

```{math}
:label: eq-pub-curv-nanotube-stiffness
\begin{aligned}
h_\varphi &= \mu_0 M_s H_{0,z} + 2A\bigl(k_z^2 + (m_{\mathrm{az}}^2 + 1)/R^2\bigr) + 2D/R,\\
h_\rho &= h_\varphi - 2 K_{u1}.
\end{aligned}
```

The two stiffness fields contain the axial and azimuthal exchange contributions. Radial anisotropy changes $h_\rho$ relative to $h_\varphi$.

3. **Open circular-arc boundary-value problem:** in the thin-shell limit ($h/R \to 0$, zero demag)
   on an open arc $\varphi \in [-\Phi_0, +\Phi_0]$ of radius $R$ with in-plane magnetization
   $\mathbf m(\varphi) = \cos\Theta(\varphi)\hat{\mathbf e}_\rho + \sin\Theta(\varphi)\hat{\mathbf e}_\varphi$,
   the equilibrium tilt profile $\Theta(\varphi)$ satisfies

```{math}
:label: eq-pub-curv-arc-bvp
\Theta''(\varphi) = \frac{K_{u1} R^2}{2 A}\sin\bigl(2\Theta(\varphi)\bigr),
\qquad
\Theta'(\pm\Phi_0) = -\left(1 + \frac{D R}{2 A}\right).
```

The differential equation sets the equilibrium tilt inside the arc. The endpoint condition balances exchange and DMI, with the geometric contribution represented by the constant 1.

(curvilinear-symbols-and-si-units)=
## Symbols and SI units

| Symbol | Meaning | SI unit |
|---|---|---:|
| $\Omega_m$ | three-dimensional magnetic domain | $\mathrm{m^3}$ |
| $\partial\Omega_m$ | geometric boundary of the magnetic domain | $\mathrm{m^2}$ |
| $\Gamma_{\mathrm{int}}$ | curved magnetic interface surface | $\mathrm{m^2}$ |
| $\mathbf r$ | position vector in global Cartesian coordinates | $\mathrm{m}$ |
| $\mathbf m$ | reduced unit magnetization vector | $1$ |
| $m_a$ | Cartesian magnetization component ($a\in\{x,y,z\}$) | $1$ |
| $m_\rho, m_\varphi, m_z$ | magnetization components in cylindrical Darboux basis | $1$ |
| $m_r$ | radial magnetization component in spherical basis | $1$ |
| $\mathbf v$ | admissible variation / FEM test function | $1$ |
| $M_s$ | saturation magnetization | $\mathrm{A\,m^{-1}}$ |
| $\mu_0$ | vacuum magnetic permeability | $\mathrm{N\,A^{-2}}$ |
| $\gamma_0$ | gyromagnetic ratio $\mu_0\lvert\gamma_e\rvert$ | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $A$ | Heisenberg exchange stiffness | $\mathrm{J\,m^{-1}}$ |
| $K_{u1}$ | second-order uniaxial anisotropy constant | $\mathrm{J\,m^{-3}}$ |
| $K_{u2}$ | fourth-order uniaxial anisotropy constant | $\mathrm{J\,m^{-3}}$ |
| $K_i$ | interfacial surface anisotropy density (iPMA) | $\mathrm{J\,m^{-2}}$ |
| $\mathbf u$ | local unit uniaxial anisotropy axis | $1$ |
| $\hat{\mathbf n}$ | local unit shell / interfacial DMI symmetry normal | $1$ |
| $\hat{\mathbf n}_\Gamma$ | local outward geometric unit normal on $\Gamma_{\mathrm{int}}$ | $1$ |
| $\boldsymbol\nu$ | outward geometric unit normal on $\partial\Omega_m$ | $1$ |
| $D$ | interfacial DMI coefficient ($C_{nv}$) | $\mathrm{J\,m^{-2}}$ |
| $\mathbf d$ | local interfacial DMI vector $D(\mathbf r)\hat{\mathbf n}(\mathbf r)$ | $\mathrm{J\,m^{-2}}$ |
| $w_{\mathrm i}$ | canonical Lifshitz interfacial DMI energy density (Form A) | $\mathrm{J\,m^{-3}}$ |
| $w_{\mathrm i}^{(B)}$ | planar derivative-inside density with Weingarten artifact | $\mathrm{J\,m^{-3}}$ |
| $E_{\mathrm{ex}}$ | total Heisenberg exchange energy | $\mathrm{J}$ |
| $E_{\mathrm{uni}}$ | total volumetric uniaxial anisotropy energy | $\mathrm{J}$ |
| $E_{\mathrm{iPMA}}$ | total interfacial surface anisotropy energy | $\mathrm{J}$ |
| $E_{\mathrm i}$ | total interfacial DMI energy | $\mathrm{J}$ |
| $\mathbf H_{\mathrm{uni}}$ | uniaxial anisotropy effective field | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\mathrm i}$ | curvilinear interfacial DMI effective field | $\mathrm{A\,m^{-1}}$ |
| $I$ | three-dimensional identity tensor | $1$ |
| $R$ | midsurface radius of curvature of sphere or cylinder | $\mathrm{m}$ |
| $\rho$ | cylindrical radial coordinate | $\mathrm{m}$ |
| $\varphi$ | cylindrical azimuthal angle | $\mathrm{rad}$ |
| $z$ | cylindrical axial coordinate | $\mathrm{m}$ |
| $\hat{\mathbf e}_r$ | spherical radial unit vector | $1$ |
| $\hat{\mathbf e}_\rho, \hat{\mathbf e}_\varphi, \hat{\mathbf e}_z$ | orthonormal cylindrical Darboux basis vectors | $1$ |
| $h$ | normal shell thickness | $\mathrm{m}$ |
| $V_{\mathrm{shell}}$ | volume of a hollow spherical shell | $\mathrm{m^3}$ |
| $H_{0,z}$ | axial external bias magnetic field on nanotube | $\mathrm{A\,m^{-1}}$ |
| $k_z$ | axial spin-wave wavenumber | $\mathrm{rad\,m^{-1}}$ |
| $m_{\mathrm{az}}$ | azimuthal spin-wave mode index | $1$ |
| $\omega$ | spin-wave angular frequency | $\mathrm{rad\,s^{-1}}$ |
| $\Delta\omega$ | non-reciprocal frequency splitting $\omega(-m_{\mathrm{az}})-\omega(+m_{\mathrm{az}})$ | $\mathrm{rad\,s^{-1}}$ |
| $h_\rho, h_\varphi$ | diagonal Hessian stiffnesses in $(\hat{\mathbf e}_\rho,\hat{\mathbf e}_\varphi)$ basis | $\mathrm{J\,m^{-3}}$ |
| $\Theta$ | local tilt angle of $\mathbf m$ from $\hat{\mathbf e}_\rho$ on circular arc | $\mathrm{rad}$ |
| $\Phi_0$ | half-opening angle of circular arc | $\mathrm{rad}$ |
| $\Delta x, \Delta y, \Delta z$ | FDM Cartesian grid spacings | $\mathrm{m}$ |
| $\vartheta_i$ | FDM cut-cell volume fill fraction in cell $i$ | $1$ |
| $\vartheta_{\min}$ | minimum active cut-cell fill fraction floor ($0.05$) | $1$ |
| $f_{i\to j}$ | FDM face aperture fraction between cells $i$ and $j$ | $1$ |
| $A_{\mathrm{face},b}$ | full Cartesian cell face area normal to axis $b$ | $\mathrm{m^2}$ |
| $\hat{\mathbf e}_{i\to j}$ | directed Cartesian unit axis vector from cell $i$ to cell $j$ | $1$ |
| $\mathcal N_{\mathrm{act}}(i)$ | set of active Cartesian neighbor cells of FDM cell $i$ | $1$ |
| $\mathbf d_i$ | cell-centered interfacial DMI vector $D_i\hat{\mathbf n}_i$ in FDM cell $i$ | $\mathrm{J\,m^{-2}}$ |
| $\mathbf d_{ij}$ | arithmetic face average $\frac{1}{2}(\mathbf d_i+\mathbf d_j)$ | $\mathrm{J\,m^{-2}}$ |
| $\mathbf D_{i\to j}$ | discrete FDM Bond-Moriya vector on bond $i\to j$ | $\mathrm{J}$ |
| $V_i$ | effective FDM cell volume $\vartheta_i\Delta x\Delta y\Delta z$ | $\mathrm{m^3}$ |
| $E_{\mathrm i}^{\mathrm{FDM}}$ | discrete total curvilinear FDM interfacial DMI energy | $\mathrm{J}$ |
| $\mathbf H_{\mathrm i,i}^{\mathrm{FDM}}$ | discrete curvilinear FDM interfacial DMI field in cell $i$ | $\mathrm{A\,m^{-1}}$ |
| $\mathcal E_m$ | set of magnetic volume elements in FEM mesh | $1$ |
| $Q_e$ | quadrature rule and points on FEM element $e$ | $1$ |
| $N$ | number of active P1 magnetic nodes in FEM mesh | $1$ |
| $\mathcal N(i)$ | set of CSR neighbor nodes connected to FEM node $i$ | $1$ |
| $\mathbf m_h$ | discrete P1 nodal magnetization field in FEM | $1$ |
| $\mathbf m_i, \mathbf m_j$ | magnetization unit vectors at discrete cells or nodes $i, j$ | $1$ |
| $\tilde{\phi}_{e,i}$ | oriented P1 shape function of node $i$ on FEM element $e$ | $1$ |
| $w_q$ | reference quadrature weight at point $q\in Q_e$ | $1$ |
| $J_e$ | geometric mapping Jacobian determinant on FEM element $e$ | $\mathrm{m^3}$ |
| $\mathbf d_e$ | P1-interpolated element DMI vector $\sum_a \tilde{\phi}_{e,a}(q)\mathbf d_a$ | $\mathrm{J\,m^{-2}}$ |
| $\mathbf d_{ij}^{\mathrm{int}}$ | skew-symmetric FEM CSR edge vector for curvilinear iDMI | $\mathrm{J}$ |
| $\mathbf R_i$ | nodal or cell energy gradient $\partial E/\partial\mathbf m_i$ | $\mathrm{J}$ |
| $M_{s,i}$ | local saturation magnetization at cell or node $i$ | $\mathrm{A\,m^{-1}}$ |
| $M_i^{\mathrm{lump}}$ | lumped mass-matrix nodal volume at FEM node $i$ | $\mathrm{m^3}$ |
| $\mathbf H_i^{\mathrm{DMI}}$ | nodal lumped-mass FEM DMI effective field | $\mathrm{A\,m^{-1}}$ |

(curvilinear-assumptions-and-validity)=
## Assumptions and validity

1. **Continuum micromagnetic limit.** Minimum midsurface radius of curvature
   $R_{\min} = \min(\kappa_1^{-1}, \kappa_2^{-1})$ and exchange length
   $\ell_{\mathrm{ex}} = \sqrt{2A/(\mu_0 M_s^2)}$ must greatly exceed the atomic lattice constant
   ($R_{\min} \gg a_0$).
2. **Simultaneous resolution of curvature and magnetic lengths.** Grid spacing $\Delta x$ (FDM) or
   element edge length $h_e$ (FEM) must resolve $\ell_{\mathrm{ex}}$, the DMI spiral period
   $\ell_{\mathrm{DMI}} = 4\pi A/|D|$, and the local radius of curvature $R(\mathbf r)$ (for
   conformal FEM shells, keep chordal ratio $h_e / R \le 0.15$).
3. **Non-singular normal field support.** The local normal vector $\mathbf n(\mathbf r)$ must have
   strictly positive norm ($\|\mathbf n(\mathbf r)\| > 10^{-8}$) at every active magnetic cell,
   node, or quadrature point. Applying `fm.fields.surface_normal()` to a **solid** sphere or
   **solid** cylinder containing the singular center $r = 0$ (as opposed to a hollow shell
   `fm.Difference(outer, inner)`) is rejected fail-closed with `degenerate_normal_field`—never
   silently replaced by $(0, 0, 1)$.
4. **Positive exchange on open DMI boundaries.** Whenever $\mathbf d(\mathbf r) \neq \mathbf 0$ on
   an open boundary $\partial\Omega_m$, $A(\mathbf r) > 0$ is required so the natural boundary law
   Eq. {eq}`eq-pub-curv-idmi-natural-bc` is well-posed.
5. **Vertically extruded curved waveguides.** `fm.SinWaveguide` and `fm.ArchWaveguide` sweep a
   vertical cross-section along $z \in [z_c(x) - H/2, z_c(x) + H/2]$, whose true normal thickness is
   $h_\perp(x) = H/\sqrt{1 + (z_c'(x))^2}$ and midsurface normal is
   $\hat{\mathbf n}(x) = (-z_c'(x), 0, 1)^{\mathsf T}/\sqrt{1 + (z_c'(x))^2}$. For steep slopes
   $|z_c'(x)| \gtrsim 0.1$, constant normal shell thickness requires normal-offset CAD/STEP geometry.

(curvilinear-python-api)=
## Python API and Control Room authoring

### Unified DSL descriptors for PMA and interfacial DMI

FullMag exposes geometry-driven and analytic vector fields under `fm.fields` that attach uniformly
to uniaxial anisotropy (`body.anisU`, `Material(anisU=...)`, `body.set_material_field("anisotropy_axis", ...)`)
and interfacial DMI (`body.dmi_interface_normal`, `fm.InterfacialDMI(D=..., interface_normal=...)`):

| Python | Type | Default | SI unit | Validation | Meaning | Backend support | ProblemIR |
|---|---|---|---|---|---|---|---|
| `InterfacialDMI.D` | `float` | required | $\mathrm{J\,m^{-2}}$ | finite real scalar; both signs and zero allowed | interfacial DMI strength and chirality sign | FDM/FEM CPU/GPU | `energy_terms[].D` |
| `InterfacialDMI.interface_normal` | `Sequence[float] \| MaterialParameterField \| None` | `None` | $1$ | None defaults to `(0, 0, 1)`; 3-tuple finite non-zero; vector field `component_count == 3`, non-singular norm $> 10^{-8}$ | $C_{nv}$ symmetry normal (uniform or curvilinear) | FDM CPU/GPU (FP64) & FEM CPU/GPU (FP64); FDM GPU FP32 rejected fail-closed | `energy_terms[].interface_normal / interface_normal_field` |
| `fm.fields.surface_normal` | `MaterialParameterField` | `polarity="outward", source="auto"` | $1$ | `polarity in {"outward", "inward"}`; `source in {"auto", "analytic_sdf", "cad_brep", "mesh_harmonic"}` | geometry-resolved unit surface normal field on curved shells | FDM CPU/GPU (FP64) & FEM CPU/GPU (FP64) | `material_parameter_fields[].value / energy_terms[].interface_normal_field` |
| `fm.fields.vector_function` | `MaterialParameterField` | `frame="object"` | $1$ | 3-tuple of `field_expr.v1` expressions `(fx, fy, fz)` or callable returning 3 expressions; `frame in {"object", "world"}`; norm $> 10^{-8}$ | analytic 3-component vector field for anisotropy axis or DMI normal | FDM CPU/GPU (FP64) & FEM CPU/GPU (FP64) | `material_parameter_fields[].value / energy_terms[].interface_normal_field` |
| `fm.fields.sampled` | `MaterialParameterField` | required | $1$ | non-empty `asset_id`, `component_count=3`, `location in {"cell", "node"}`, finite triples with norm $> 10^{-12}$ | explicit mesh- or grid-aligned 3-vector normal asset | FDM CPU/GPU (FP64) & FEM CPU/GPU (FP64) | `material_field_assets[]` |

See {doc}`/python-api/materials/spatial-parameter-fields` for complete constructor parameter tables
and {doc}`/python-api/interactions/interfacial-dmi` for the `InterfacialDMI` class contract.

### Interactive Control Room authoring

In Control Room, the **Material**, **Physics** (Uniaxial Anisotropy and Interfacial DMI), and
**Region** Inspectors share a single canonical curvilinear vector-field editor (`Uniform`,
`Surface normal`, `Vector fn`, `Sampled`). Switching an anisotropy axis or DMI normal to
`Surface normal` exposes `polarity` (`outward` / `inward`) and `source` (`auto`, `analytic_sdf`,
`cad_brep`, `mesh_harmonic`), enforces the FDM FP64 precision hint, and exports identical canonical
Python (`fm.fields.surface_normal(...)` / `fm.fields.vector_function(...)`). See
{doc}`/frontend/inspectors/objects-and-materials` and
{doc}`/frontend/inspectors/physics-antennas-and-transport`.

### Stage-first example 1: FEM GPU spherical shell with `fm.fields.surface_normal`

```python
# %% Configure strict FP64 FEM GPU study for a hollow spherical magnetic shell
import fullmag as fm

nm = 1.0e-9

study = fm.study("spherical_shell_curvilinear_fem_gpu")
study.engine("fem")
study.device("gpu", precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(160 * nm, 160 * nm, 160 * nm),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(
    minimum_element_size=4 * nm,
    maximum_element_size=30 * nm,
    maximum_element_growth_rate=1.7,
    grading="geometric",
)

# %% Hollow spherical shell (R = 30 nm, h = 1.5 nm) with surface-normal PMA and iDMI
outer = fm.Sphere(radius=30.75 * nm, name="outer_sphere")
inner = fm.Sphere(radius=29.25 * nm, name="inner_sphere")
shell = study.geometry(
    fm.Difference(outer, inner, name="spherical_shell"),
    name="spherical_shell",
)
shell.Ms = 8.0e5
shell.Aex = 1.3e-11
shell.alpha = 0.05
shell.Ku1 = 4.5e5
shell.anisU = fm.fields.surface_normal(polarity="outward", source="analytic_sdf")
shell.Dind = 1.5e-3
shell.dmi_interface_normal = fm.fields.surface_normal(polarity="outward", source="auto")
shell.m = fm.texture.uniform(0.0, 0.0, 1.0)

# %% Interactions and projected-gradient relaxation stage
study.exchange()
study.demag(realization="poisson_robin")
study.stages.add_relax(
    stage_id="relax_spherical_shell",
    algorithm="projected_gradient_bb",
    max_steps=50_000,
    tolT=1.0e-7,
)
```

### Stage-first example 2: FDM GPU cylindrical nanotube with `fm.fields.vector_function` and T0+ cut-cell

```python
# %% Configure strict FP64 FDM GPU study with T0+ cut-cell apertures and radial vector_function
import fullmag as fm

nm = 1.0e-9

study = fm.study("nanotube_curvilinear_fdm_cutcell")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")
study.fdm(
    default_cell=(2 * nm, 2 * nm, 2 * nm),
    boundary_correction="volume",
    boundary_phi_floor=0.05,
)

# %% Hollow cylindrical nanotube (R = 25 nm, h = 4 nm) with analytic radial normal field
tube_outer = fm.Cylinder(radius=27 * nm, height=120 * nm, name="tube_outer")
tube_inner = fm.Cylinder(radius=23 * nm, height=120 * nm, name="tube_inner")
tube = study.geometry(
    fm.Difference(tube_outer, tube_inner, name="nanotube"),
    name="nanotube",
)
tube.Ms = 8.0e5
tube.Aex = 1.3e-11
tube.alpha = 0.02
tube.Ku1 = 4.0e5
radial_axis = fm.fields.vector_function(("x", "y", "0"), frame="object", unit="1")
tube.anisU = radial_axis
tube.Dind = 1.5e-3
tube.dmi_interface_normal = radial_axis
tube.m = fm.texture.uniform(0.0, 0.0, 1.0)

# %% Exchange + Bond-Moriya iDMI relaxation stage
study.exchange()
study.stages.add_relax(
    stage_id="relax_nanotube",
    algorithm="projected_gradient_bb",
    max_steps=10_000,
    tolT=1.0e-6,
)
```

(curvilinear-problem-ir)=
## ProblemIR lowering

Both Python DSL authoring and Control Room Inspector edits lower to the same backend-neutral
`ProblemIR` representation. Existing uniform interfacial DMI retains `"interface_normal": [nx, ny, nz]`,
while curvilinear descriptors serialize into `"interface_normal_field"` on `EnergyTermIR` and into
`"material_parameter_fields"` for `anisotropy_axis`:

```json
{
  "energy_terms": [
    {
      "kind": "interfacial_dmi",
      "D": 0.0015,
      "interface_normal_field": {
        "kind": "surface_normal",
        "polarity": "outward",
        "source": "auto"
      }
    }
  ],
  "material_parameter_fields": [
    {
      "assignment_id": "spherical_shell:object:anisotropy_axis",
      "owner_object": "spherical_shell",
      "parameter": "anisotropy_axis",
      "value": {
        "kind": "surface_normal",
        "polarity": "outward",
        "source": "analytic_sdf"
      },
      "priority": 0,
      "conflict_policy": "error"
    }
  ]
}
```

For `fm.fields.vector_function(("x", "y", "0"), frame="object", unit="1")`, the descriptor lowers to:

```json
{
  "kind": "vector_function",
  "function": {
    "expression_version": "field_expr.v1",
    "outputs": ["x", "y", "0"]
  },
  "frame": "object",
  "unit": "1"
}
```

(curvilinear-round-trip-and-failure-semantics)=
## Round-trip, provenance, and failure semantics

FullMag separates four contract layers across Python, `ProblemIR`, `fullmag-plan`, and Control Room:

- **Requested intent:** preserves the exact user choice of solver (`fdm`, `fem`, `auto`), device
  (`cpu`, `gpu`, `auto`), precision (`double`, `single`), mode (`strict`, `extended`), and normal
  descriptor (`surface_normal` with `polarity`/`source`, `vector_function`, or `sampled`) without
  loss across JSON serialization and Control Room Python script export. `"auto"` is never erased
  from provenance.
- **Resolved execution:** records the concrete numerical operator selected by `fullmag-plan`
  (`fdm_bond_moriya_staircase_fp64`, `fdm_bond_moriya_cutcell_t0_fp64`,
  `fem_p1_csr_quadrature_curvilinear_fp64`), the actual geometry resolution tier (`analytic_sdf`,
  `cad_brep`, `mesh_harmonic`, `vector_function`, or `sampled`), the SHA-256 digest of the
  resolved normal buffer, and `fallback_count = 0`.
- **Validation errors:** typed fail-closed rejections raised before GPU/CPU resource allocation:
  1. `degenerate_normal_field` — raised when $\|\mathbf n(\mathbf r)\| \le 10^{-8}$ at any active
     cell, node, or quadrature point (for example `surface_normal` on a solid sphere containing $r = 0$);
  2. `fdm_dmi_missing_exchange_on_open_boundary` — raised when $D(\mathbf r) \neq 0$ on an open
     boundary cell with $A(\mathbf r) \le 0$;
  3. `sampled_material_field_length_mismatch` / `sampled_material_field_owner_mismatch` — raised
     when a `Sampled` 3-vector asset does not match the active cell/node count or support location;
  4. `mixed_dmi_channels_forbidden` — raised when combining `RotatedInterfacialDMI` with
     `InterfacialDMI`.
- **Unsupported combinations:** rejected fail-closed with zero silent fallback:
  1. `precision="single"` (`FP32`) on `FDM GPU` with spatially varying material fields
     (`anisotropy_axis_field`, `ku1_field`, or curvilinear/non-$+\hat{\mathbf z}$ $\mathbf d_i$)
     is rejected with `spatial_material_requires_fp64`;
  2. forced `device="gpu"` without a compiled/verified GPU path fails closed and never falls back
     silently to CPU;
  3. scalar field descriptors (`fm.fields.function`, `linear`, `radial`) assigned to vector
     parameters (`anisotropy_axis`, `dmi_interface_normal`), or vector descriptors assigned to
     scalar parameters, fail closed in `ProblemIR` validation and UI authoring.

(curvilinear-discrete-realization)=
## Discrete realization across all four execution lanes

### Conservative 3D FDM Bond-Moriya operator and T0+ cut-cell (`FDM CPU` and `FDM GPU`)

Let active Cartesian cells of dimensions $\Delta x \times \Delta y \times \Delta z$ carry
sub-cell volume fill fractions $\vartheta_i \in [\vartheta_{\min}, 1]$ ($\vartheta_{\min} = 0.05$,
$V_i = \vartheta_i\Delta x\Delta y\Delta z$; $\vartheta_i \equiv 1$ on a binary staircase grid) and
symmetric face aperture fractions $f_{i\to j} = f_{j\to i} \in [0, 1]$ between active neighbors
$i$ and $j = i \pm \hat{\mathbf e}_b$ ($b\in\{x,y,z\}$, full face area
$A_{\mathrm{face},b} = \Delta x\Delta y\Delta z/\Delta x_b$). A strict **vacuum isolation
invariant** enforces $f_{i\to j} \equiv 0$ whenever either cell $i$ or $j$ is inactive
($\vartheta \le \vartheta_{\min}$, $\mathbf m = \mathbf 0$), preventing spurious coupling to zero
vacuum vectors across both T0+ exchange and Bond-Moriya iDMI.

Each active cell stores $\mathbf d_i = D_i\hat{\mathbf n}_i \in \mathbb R^3$. On every active
interior bond we form the **arithmetic face average**
$\mathbf d_{ij} = \frac{1}{2}(\mathbf d_i + \mathbf d_j)$ and the strictly antisymmetric discrete
Moriya vector:

```{math}
:label: eq-pub-curv-fdm-bond-moriya-vector
\mathbf D_{i\to j}
= f_{i\to j}\,A_{\mathrm{face},b}\,
\bigl(\hat{\mathbf e}_{i\to j} \times \mathbf d_{ij}\bigr)
= -\mathbf D_{j\to i},
\qquad
\mathbf d_{ij} = \frac{1}{2}\bigl(\mathbf d_i + \mathbf d_j\bigr).
```

The shared face uses the arithmetic mean of the neighbouring DMI vectors. Reversing the bond reverses the discrete Moriya vector.

The discrete total energy, exact cell gradient $\mathbf R_i = \partial E_{\mathrm i}^{\mathrm{FDM}}/\partial\mathbf m_i$,
and effective field on both `FDM CPU` and `FDM GPU` (FP64) are

```{math}
:label: eq-pub-curv-fdm-energy-field
E_{\mathrm i}^{\mathrm{FDM}}(\mathbf m)
= \frac{1}{2}\sum_{i}\sum_{j\in\mathcal N_{\mathrm{act}}(i)}
\mathbf D_{i\to j}\cdot(\mathbf m_j \times \mathbf m_i),
\qquad
\mathbf R_i = \sum_{j\in\mathcal N_{\mathrm{act}}(i)} \mathbf D_{i\to j}\times\mathbf m_j,
\qquad
\mathbf H_{\mathrm i,i}^{\mathrm{FDM}}
= -\frac{\mathbf R_i}{\mu_0 M_{s,i} V_i}.
```

The factor of one half counts each bond once. Differentiating the bond energy gives $\mathbf R_i$, which is converted to a field using the magnetic moment of the cell.

Key properties of Eqs. {eq}`eq-pub-curv-fdm-bond-moriya-vector`–{eq}`eq-pub-curv-fdm-energy-field`:

- **Why arithmetic averaging rather than harmonic averaging:** on curved shells, Cartesian
  projections $d_{x,i}, d_{y,i}, d_{z,i}$ smoothly cross zero and flip sign between adjacent cells
  ($d_i d_j < 0$, $d_i + d_j \approx 0$). Component-wise harmonic averaging $2 d_i d_j / (d_i + d_j)$
  suffers a pole singularity $\pm\infty$ exceeding $10^4|D|$ at every sign change. Arithmetic
  averaging stays bounded by $\max_i\|\mathbf d_i\|$, achieves $O(\Delta x^2)$ accuracy, and
  preserves sharp domain boundaries because active–vacuum bonds are excluded by $f_{i\to j} \equiv 0$.
- **Machine-precision backward compatibility with $+\hat{\mathbf z}$ FDM:** for uniform
  $\mathbf d_i = (0, 0, D)^{\mathsf T}$ and $\vartheta_i = f_{i\to j} = 1$, Eq.
  {eq}`eq-pub-curv-fdm-energy-field` reduces **identically to machine precision ($<10^{-14}$)**
  on every interior, face, edge, and corner cell to FullMag's existing central $+\hat{\mathbf z}$
  stencil plus Rohart–Thiaville ghost boundary correction—while also operating cleanly on
  single-voxel-thick curved shells.
- **Exact discrete self-adjointness and $\nabla\times\mathbf d$ recovery:** because
  $\mathbf D_{j\to i} = -\mathbf D_{i\to j}$, the operator matrix satisfies $K = K^{\mathsf T}$
  for arbitrary $\mathbf d_i$, and its interior Taylor expansion recovers the complete strong-form
  field Eq. {eq}`eq-pub-curv-idmi-strong-field` including the curl term to $O(\Delta x^2)$.
- **FP64 CUDA execution (`dmi_bond_moriya.cuh`):** device-resident SoA arrays
  `dmi_dx, dmi_dy, dmi_dz` (`double*`) execute inside single-grid, multilayer, energy-density
  (`EDEN_DMI`), and PGBB relaxation kernels without host transfers or atomics.

### Quadrature-assembled skew-symmetric CSR operator in FEM (`FEM CPU` and `FEM GPU`)

On `FEM CPU` and `FEM GPU`, P1 nodal magnetization
$\mathbf m_h(\mathbf x) = \sum_{i=0}^{N-1} \mathbf m_i \phi_i(\mathbf x)$ substituted directly into
the unintegrated first variation Eq. {eq}`eq-pub-curv-idmi-first-variation` preserves the exact
skew-symmetric CSR edge structure $\mathbf d_{ji}^{\mathrm{int}} = -\mathbf d_{ij}^{\mathrm{int}}$
for **arbitrarily spatially varying** $\mathbf d(\mathbf x) = D(\mathbf x)\hat{\mathbf n}(\mathbf x)$
simply by moving the cross product with the P1-interpolated nodal vector
$\mathbf d_e(q) = \sum_a \tilde{\phi}_{e,a}(q)\mathbf d_a$ ($\mathbf d_a = D_a\hat{\mathbf n}_a$)
**inside the element quadrature loop**:

```{math}
:label: eq-pub-curv-fem-csr-edge-vector
\mathbf d_{ij}^{\mathrm{int}}
= \sum_{e\in\mathcal E_m} \sum_{q\in Q_e} w_q J_e(q)\,
\Bigl(
\tilde{\phi}_{e,i}(q)\,\nabla\tilde{\phi}_{e,j}(q)
- \tilde{\phi}_{e,j}(q)\,\nabla\tilde{\phi}_{e,i}(q)
\Bigr) \times \mathbf d_e(q),
\qquad
\mathbf d_{ii}^{\mathrm{int}} = \mathbf 0,
\quad
\mathbf d_{ji}^{\mathrm{int}} = -\mathbf d_{ij}^{\mathrm{int}}.
```

The quadrature sum integrates the local DMI vector with gradients of the basis functions. Exchanging node indices changes the sign, and the diagonal contribution vanishes.

Runtime evaluation on both `FEM CPU` and `FEM GPU` remains **completely unchanged**:

```{math}
:label: eq-pub-curv-fem-csr-runtime
\mathbf R_i = \sum_{j\in\mathcal N(i)} \mathbf d_{ij}^{\mathrm{int}} \times \mathbf m_j,
\qquad
\mathbf H_i^{\mathrm{DMI}} = -\frac{\mathbf R_i}{\mu_0 M_{s,i} M_i^{\mathrm{lump}}},
\qquad
E_{\mathrm i}(\mathbf m_h) = \frac{1}{2}\sum_{i=0}^{N-1} \mathbf m_i\cdot\mathbf R_i.
```

The node field follows from the assembled energy gradient and the lumped nodal volume. The factor of one half in the energy accounts for the quadratic form.

Because $\mathbf d_e(q)$ is static with respect to the mesh, it is integrated **once at CSR
assembly** in `build_gpu_dmi_csr_from_mfem`:

- **Exact quadrature order by element family:** on affine `tet4` simplices, the integrand has
  polynomial degree $1 + 0 + 1 = 2$, integrated exactly by `order = 2` Gauss quadrature; on
  multilinear `prism6`, `pyramid5`, and `hex8` curved-shell elements, base-plane products reach
  degree $3$, so curvilinear CSR assembly elevates quadrature automatically to `order = 3`
  (`3 * fe->GetOrder()`). Pointwise antisymmetry guarantees
  $\mathbf d_{ji}^{\mathrm{int}} = -\mathbf d_{ij}^{\mathrm{int}}$ to machine precision.
- **Zero GPU runtime overhead:** existing CUDA CSR SpMV kernels (`dmi_csr_field_energy_kernel`,
  compensated `dmi_csr_energy_difference_kernel`, and periodic `P^T D P` reduction) execute
  curvilinear shells with **zero edits to GPU runtime kernels**.
- **Automatic curved natural boundary law:** because Eq. {eq}`eq-pub-curv-fem-csr-edge-vector`
  comes directly from the weak first variation Eq. {eq}`eq-pub-curv-idmi-first-variation`, the
  curved boundary law Eq. {eq}`eq-pub-curv-idmi-natural-bc` holds naturally with $O(h^2)$ accuracy
  and zero explicit boundary penalty integrals.

```{figure} /_static/diagrams/curvilinear-fdm-bond-moriya-and-cutcell.svg
:alt: Three-panel numerical discretization diagram showing (a) the conservative 3D FDM Bond-Moriya stencil on a curved shell with T0+ cut-cell fill fractions theta_i, symmetric face apertures f_{i->j}, and strict vacuum face isolation f_{i->vac} = 0, (b) smooth second-order arithmetic bond averaging versus the harmonic-mean pole singularity across n_x = 0, and (c) conformal P1 FEM quadrature-level CSR edge assembly d_ij^{int} = -d_ji^{int} requiring zero GPU SpMV kernel edits.
:width: 100%
:name: fig-curvilinear-fdm-bond-moriya-and-cutcell
:figclass: fm-physics-figure

Discrete operator design across FDM and FEM: **(a)** conservative 3D FDM Bond-Moriya stencil on a curved shell cross-section showing T0+ cut-cell fill fractions $\vartheta_i$, symmetric interior face apertures $f_{i\to j} = f_{j\to i}$, and strict vacuum isolation $f_{i\to\mathrm{vac}} \equiv 0$; **(b)** exact comparison of FullMag's bounded $O(\Delta x^2)$ arithmetic face average $\frac{1}{2}(\mathbf d_i+\mathbf d_j)$ against the harmonic-mean pole singularity $2 d_i d_j / (d_i+d_j) \to \pm\infty$ across the zero crossing $n_x(\varphi) = \cos\varphi = 0$; **(c)** conformal P1 FEM quadrature CSR assembly on a radially flared `prism6` curved-shell element, interpolating $\mathbf d_e(q)$ at Gauss points (`order = 2` on `tet4`, `order = 3` on `prism6`/`pyramid5`/`hex8`) to produce skew-symmetric edge vectors $\mathbf d_{ij}^{\mathrm{int}} = -\mathbf d_{ji}^{\mathrm{int}}$ consumed directly by unchanged CUDA SpMV kernels.
```

### Four-tier planner normal-resolution pipeline

`crates/fullmag-plan/src/surface_normal.rs` resolves `fm.fields.surface_normal(...)` deterministically
through four ordered tiers before normalizing every active vector and enforcing
$\|\mathbf n\| > 10^{-8}$ (`degenerate_normal_field`):

1. **Tier 1 — `analytic_sdf`:** closed-form signed-distance gradient
   $\pm\nabla\Phi(\mathbf x)/\|\nabla\Phi(\mathbf x)\|$ for curved primitives and CSG shells
   (`Sphere`, `Ellipsoid`, `Cylinder`, hollow spherical/cylindrical shells, `Cone`, `Torus`,
   `SinWaveguide`, `ArchWaveguide` under rigid transforms).
2. **Tier 2 — `cad_brep`:** exact OpenCASCADE/Gmsh parametric surface normal $(u, v)$ evaluated
   on B-rep shell faces during FEM mesh generation.
3. **Tier 3 — `mesh_harmonic`:** area-weighted boundary triangle normals
   $\mathbf N_i = \sum_{f\ni i} S_f \hat{\boldsymbol\nu}_f$ extracted on imported `.stl`/`.msh`
   shells and smoothly extended to multi-layer interior nodes via the screened Laplace problem
   $(M + \ell_n^2 K)\mathbf N = \mathbf 0$ with Dirichlet trace $\mathbf N|_{\Gamma_{\mathrm{int}}} = \hat{\mathbf n}_\Gamma$.
4. **Tier 4 — `vector_function` / `sampled`:** direct `field_expr.v1` evaluation $(f_x, f_y, f_z)$
   or validated mesh-/grid-aligned 3-component `Sampled` asset.

```{figure} /_static/diagrams/curvilinear-four-tier-normal-pipeline.svg
:alt: End-to-end architecture schematic tracing curvilinear surface-normal authoring in Python DSL and Control Room Inspectors through canonical ProblemIR requested intent and the deterministic four-tier normal-resolution pipeline (analytic_sdf, cad_brep, mesh_harmonic, vector_function/sampled) with fail-closed validation gates into the four separate execution lanes (FDM CPU, FDM GPU FP64, FEM CPU, FEM GPU FP64) and resolved provenance receipts.
:width: 100%
:name: fig-curvilinear-four-tier-normal-pipeline
:figclass: fm-physics-figure

End-to-end curvilinear pipeline: **(a)** unified authoring in Python DSL and Control Room Material/Physics/Region Inspectors; **(b)** lossless `ProblemIR` preserving requested intent (`VectorFieldSpecIR`, `anisotropy_axis`, `interface_normal_field`); **(c)** deterministic four-tier planner normal resolution (`analytic_sdf` $\to$ `cad_brep` $\to$ `mesh_harmonic` $\to$ `vector_function`/`sampled`) guarded by fail-closed `degenerate_normal_field` and `spatial_material_requires_fp64` checks; **(d)** separate execution across all four lanes (`FDM CPU`, `FDM GPU FP64`, `FEM CPU`, `FEM GPU FP64`) with SHA-256 buffer provenance and `fallback_count = 0`.
```

### Four-lane support matrix

| Solver | Device | Spatially varying PMA (`anisotropy_axis`) | Curvilinear iDMI ($\mathbf d = D\hat{\mathbf n}$) | Curved boundary & geometry support |
|---|---|---|---|---|
| `FDM` | `CPU` | `implemented` (`surface_normal`, `vector_function`, `Sampled`, regions, Voronoi) | `implemented`: conservative Bond-Moriya Eq. {eq}`eq-pub-curv-fdm-energy-field` (exact $+\hat{\mathbf z}$ parity $<10^{-14}$) | `implemented`: T0+ cut-cell SDF fill fractions $\vartheta_i$ & vacuum-isolated apertures $f_{i\to j}$ |
| `FDM` | `GPU` | `implemented` in **FP64** (SoA `anis_u{x,y,z}`; FP32 fail-closed) | `implemented` in **FP64** (`dmi_bond_moriya.cuh`, SoA `dmi_d{x,y,z}`); verified on RTX 4080 SUPER (`compute-sanitizer`: `0 errors`); FP32 fail-closed | `implemented` in **FP64**: T0+ cut-cell exchange & Bond-Moriya iDMI with strict vacuum isolation |
| `FEM` | `CPU` | `implemented` (`surface_normal`, `vector_function`, `Sampled` P1 nodal) | `implemented`: quadrature CSR Eq. {eq}`eq-pub-curv-fem-csr-edge-vector` (`order=2` `tet4`, `order=3` `prism6`/`pyramid5`/`hex8`) | Conformal 3D shells (`tet4`, `prism6`, `mixed_p1`) with automatic curved BC Eq. {eq}`eq-pub-curv-idmi-natural-bc` |
| `FEM` | `GPU` | `implemented` in **FP64** (`anisotropy_kernels.cu`) | `implemented` in **FP64**: identical quadrature CSR (0 GPU SpMV kernel edits); CPU↔GPU parity $<10^{-12}$ on RTX 4080 SUPER (`0 errors`) | Identical device CSR operator across RK, PGBB/NCG relaxation, and Control Room authoring |

(curvilinear-implementation-mapping)=
## Implementation mapping

Module ownership preserves strict separation between public DSL authoring, canonical IR, planner
normal resolution, and per-lane native execution:

- **Python DSL:** `packages/fullmag-py/src/fullmag/fields.py` (`surface_normal`, `sampled`),
  `packages/fullmag-py/src/fullmag/model/field_function.py` (`vector_function`),
  `packages/fullmag-py/src/fullmag/model/energy.py` (`class InterfacialDMI`), and
  `packages/fullmag-py/src/fullmag/model/structure.py` (`class Material`).
- **Canonical IR & planning:** `crates/fullmag-ir/src/study.rs` (`EnergyTermIR`),
  `crates/fullmag-ir/src/model.rs` (`MaterialIR`), `crates/fullmag-ir/src/plan.rs`
  (`FdmMaterialIR`, `FemPlanIR`, `BoundaryGeometryIR`), `crates/fullmag-plan/src/surface_normal.rs`
  (`resolve_surface_normal_points`, `build_curved_sdf_for_shape`),
  `crates/fullmag-plan/src/boundary_geometry.rs` (`compute_boundary_geometry`),
  `crates/fullmag-plan/src/material.rs` (`resolve_spatial_vector_parameter_for_owners`),
  `crates/fullmag-plan/src/fdm.rs` (`fdm_supports_interfacial_dmi_normal`), and
  `crates/fullmag-plan/src/fem.rs` (`resolve_interfacial_dmi_normal`).
- **FDM native lanes:** `crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs` (`interfacial_dmi_field`),
  `crates/fullmag-engine/src/fdm/cpu/fields/anisotropy.rs` (`PreparedUniaxialAnisotropy`),
  `backends/fdm/gpu/cuda/interactions/dmi_bond_moriya.cuh` (`bond_moriya_dmi_residual_fp64`),
  `backends/fdm/gpu/cuda/interactions/demag_fp64.cu` (`anisotropy_field_fp64_kernel`),
  `backends/fdm/gpu/cuda/interactions/multilayer_anisotropy.cu` (`multilayer_anisotropy_field_kernel`),
  and `backends/fdm/gpu/cuda/interactions/exchange_t0_fp64.cu` (`exchange_field_t0_fp64_kernel`).
- **FEM native lanes:** `backends/fem/gpu/cuda/interactions/dmi/dmi_csr_operator.cpp`
  (`build_gpu_dmi_csr_from_mfem`), `backends/fem/gpu/cuda/interactions/dmi/dmi_csr_kernels.cu`
  (`dmi_csr_field_energy_kernel`), `backends/fem/cpu/mfem/interactions/dmi.cpp`
  (`set_dmi_interface_normal_field`), `backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp`
  (`compute_interfacial_dmi_field`), `backends/fem/src/dmi_weak_residual.cpp`
  (`dmi_accumulate_interfacial_residual`), `backends/fem/cpu/mfem/interactions/anisotropy_uniaxial.cpp`
  (`compute_uniaxial_anisotropy_field`), and
  `backends/fem/gpu/cuda/interactions/anisotropy/anisotropy_kernels.cu`
  (`uniaxial_anisotropy_field_energy_blocks_kernel`).
- **Control Room UI:** `apps/control-room/src/modules/inspector/inspectors/objects/curvilinearNormalField.ts`
  (`function parseCurvilinearVectorField`).

(curvilinear-validation)=
## Validation and benchmark results

Every continuum identity, discrete operator property, and native CPU/GPU execution lane has been
verified across symbolic, analytical, and hardware-executed contract tests:

1. **Symbolic variational calculus (`SymPy`, `scripts/test_curvilinear_geometries_physics_analytics.py`):**
   exact symbolic proofs of Eqs. {eq}`eq-pub-curv-exchange-darboux-cylinder`,
   {eq}`eq-pub-curv-form-b-spurious-anisotropy`, {eq}`eq-pub-curv-idmi-ibp`,
   {eq}`eq-pub-curv-idmi-strong-field`, and {eq}`eq-pub-curv-idmi-natural-bc` (**14/14 analytics
   tests PASS**).
2. **Open curved circular-arc BVP convergence ($R = 40\,\mathrm{nm}$, $h = 4\,\mathrm{nm}$,
   $\Phi_0 = \pi/4$, $A = 13\,\mathrm{pJ\,m^{-1}}$, $K_{u1} = 0.6\,\mathrm{MJ\,m^{-3}}$,
   $D = 0.8\,\mathrm{mJ\,m^{-2}}$):** exact `scipy.integrate.solve_bvp` solution of Eq.
   {eq}`eq-pub-curv-arc-bvp` compared against fixed-axis, staircase FDM, cut-cell T0+ FDM, and
   conformal P1 FEM CSR:

   | Model and discretization | RMS $\Theta(\varphi)$ error [$\mathrm{rad}$] | RMS error [$^\circ$] | Improvement over fixed axis |
   |---|---:|---:|---:|
   | Fixed apex axis $+\hat{\mathbf e}_x$ (non-curvilinear bug) | $4.347\times 10^{-1}$ | $24.91^\circ$ | $1.0\times$ |
   | Staircase FDM Bond-Moriya ($\Delta x = 2\,\mathrm{nm}$) | $8.971\times 10^{-3}$ | $0.514^\circ$ | $48.5\times$ |
   | Cut-cell T0+ SDF FDM Bond-Moriya ($\Delta x = 2\,\mathrm{nm}$) | $4.075\times 10^{-3}$ | $0.233^\circ$ | $106.7\times$ |
   | Conformal P1 `tet4` FEM CSR ($N_\varphi = 24$) | $2.976\times 10^{-3}$ | $0.171^\circ$ | $146.1\times$ |
   | Conformal P1 `tet4` FEM CSR ($N_\varphi = 48$) | $7.944\times 10^{-4}$ | $0.046^\circ$ | $547.2\times$ |

3. **Cylindrical nanotube spin-wave non-reciprocity ($R = 25\,\mathrm{nm}$, $m_{\mathrm{az}} = \pm 2$,
   $k_z = 40\,\mathrm{\mu m^{-1}}$):** discrete 3D Cartesian eigenvalue spectrum converges at second
   order $O(N_\varphi^{-2})$ ($3.99\times$ error drop per doubling across
   $N_\varphi = 48 \to 96 \to 192 \to 384$; relative error $< 3\times 10^{-4}$ at $N_\varphi = 384$)
   to the exact analytical splitting Eq. {eq}`eq-pub-curv-nanotube-dispersion-splitting`
   ($\Delta f = 28.45\,\mathrm{GHz}$ at $D = 1.5\,\mathrm{mJ\,m^{-2}}$ vs. $11.65\,\mathrm{GHz}$
   for curvature alone at $D = 0$).
4. **Native GPU runtime verification on NVIDIA GeForce RTX 4080 SUPER + `compute-sanitizer --tool memcheck`:**
   - `backends/fdm/tests/curvilinear_dmi_cuda_runtime.cpp`: verified FP64 Bond-Moriya capability
     bit, FP32 fail-closed rejection, legacy $+\hat{\mathbf z}$ parity ($<10^{-13}$), `EDEN_DMI`
     volume integral parity ($<10^{-13}$), variational derivative $\mathbf H = -\delta E/\delta\mathbf m$,
     and `0 errors` under `compute-sanitizer --tool memcheck`;
   - `backends/fem/tests/curvilinear_dmi_contract.cpp`: verified `degenerate_normal_field` rejection,
     CSR skew-symmetry, variational derivative ($<10^{-12}$), 964-node `prism6` spherical shell
     radial hedgehog energy $8\pi R h D$ ($<3\%$ chordal mesh error), CPU↔GPU parity ($<10^{-12}$),
     and `0 errors` under `compute-sanitizer --tool memcheck`.

```{figure} /_static/diagrams/curvilinear-validation-arc-bvp-and-nanotube.svg
:alt: Three-panel validation figure showing (a) solved equilibrium magnetization tilt profile Theta(phi) on an open circular arc (R = 40 nm, h = 4 nm, Phi_0 = 45 deg) comparing exact curvilinear BVP, conformal FEM CSR, and the broken fixed-axis model (24.9 deg RMS error), (b) log-scale RMS error hierarchy from fixed-axis (1x) through staircase FDM (48.5x), cut-cell T0+ FDM (107x), and conformal P1 FEM CSR (146x to 547x), and (c) non-reciprocal spin-wave dispersion f(k_z) for m_az = +/-2 on an axially magnetized cylindrical nanotube (R = 25 nm) combining curvature and radial interfacial DMI.
:width: 100%
:name: fig-curvilinear-validation-arc-bvp-and-nanotube
:figclass: fm-physics-figure

Quantitative curvilinear verification benchmarks: **(a)** equilibrium tilt angle $\Theta(\varphi)$ along an open $90^\circ$ circular arc ($R = 40\,\mathrm{nm}$, $h = 4\,\mathrm{nm}$, $D = 0.8\,\mathrm{mJ\,m^{-2}}$) showing exact agreement between the continuum BVP Eq. {eq}`eq-pub-curv-arc-bvp` and conformal FEM CSR ($N_\varphi = 48$) versus the $24.9^\circ$ RMS failure of a fixed $+\hat{\mathbf e}_x$ axis; **(b)** logarithmic RMS orientation error hierarchy across discretizations, showing cut-cell T0+ halving FDM staircase error ($48.5\times \to 107\times$) and conformal FEM CSR achieving $O(h^2)$ convergence ($547\times$ improvement); **(c)** non-reciprocal spin-wave dispersion $f(k_z) = \omega/(2\pi)$ for azimuthal modes $m_{\mathrm{az}} = \pm 2$ on an axially magnetized cylindrical nanotube ($R = 25\,\mathrm{nm}$), separating geometric curvature splitting ($D = 0$, dashed) from combined curvature + radial iDMI splitting ($\Delta f = 28.45\,\mathrm{GHz}$, shaded) with $O(N_\varphi^{-2})$ discrete convergence (Otálora *et al.* 2016; Gallardo *et al.* 2022; Mimica-Figari *et al.* 2025).
```

(curvilinear-limitations)=
## Limitations

1. **First-order geometric FEM elements (`tet4`, `prism6`, `pyramid5`, `hex8`).** Curved shells
   use affine/multilinear geometry elements controlled by `curvature_factor`; isoparametric P2
   curved geometry (`SetCurvature(2)`) is deferred.
2. **General 9-component Lifshitz tensors and curvilinear $D_{2d}$.** This contract covers
   curvilinear $C_{nv}$ interfacial DMI ($\mathbf d(\mathbf r) = D(\mathbf r)\hat{\mathbf n}(\mathbf r)$)
   and rotationally invariant $T/O$ bulk DMI. General spatially rotated 9-component DMI tensors and
   curvilinear $D_{2d}$ require full spatially varying cubic triads and are tracked separately.
3. **Large-strain dynamic normal updates.** In current magnetoelastic coupling, Nanson normal
   rotation is linearized around a reference normal; dynamic time-step reassembly of
   $\mathbf d_{ij}^{\mathrm{int}}(t)$ under finite elastic shell deflections is deferred.
4. **Full 3D finite-thickness shells (no 2D manifold surface-FEM reduction).** FullMag resolves
   full 3D finite-thickness shells ($h > 0$) to preserve exact 3D Poisson / FEM-BEM magnetostatics
   without local thin-shell dipolar approximations.
5. **Bounded qualification scope.** Verified GPU contract evidence covers the documented RTX 4080
   SUPER workloads and `compute-sanitizer` memcheck gates; broader multi-scale production release
   qualification remains a separate gate.

(curvilinear-scientific-bibliography)=
## Scientific bibliography

1. Y. Gaididei, V. P. Kravchuk, and D. D. Sheka,
   “Curvature Effects in Thin Magnetic Shells,”
   *Physical Review Letters* **112**, 257203 (2014),
   [doi:10.1103/PhysRevLett.112.257203](https://doi.org/10.1103/PhysRevLett.112.257203).
2. D. D. Sheka, V. P. Kravchuk, and Y. Gaididei,
   “Curvature effects in statics and dynamics of low dimensional magnets,”
   *Journal of Physics A: Mathematical and Theoretical* **48**, 125202 (2015),
   [doi:10.1088/1751-8113/48/12/125202](https://doi.org/10.1088/1751-8113/48/12/125202).
3. R. Streubel, P. Fischer, F. Kronast, V. P. Kravchuk, D. D. Sheka, Y. Gaididei,
   O. G. Schmidt, and D. Makarov,
   “Magnetism in curved geometries,”
   *Journal of Physics D: Applied Physics* **49**, 363001 (2016),
   [doi:10.1088/0022-3727/49/36/363001](https://doi.org/10.1088/0022-3727/49/36/363001).
4. D. D. Sheka, O. V. Pylypovskyi, P. Landeros, Y. Gaididei, A. Kákay, and D. Makarov,
   “Nonlocal chiral symmetry breaking in curvilinear magnetic shells,”
   *Communications Physics* **3**, 128 (2020),
   [doi:10.1038/s42005-020-0387-2](https://doi.org/10.1038/s42005-020-0387-2).
5. V. P. Kravchuk, D. D. Sheka, R. Streubel, D. Makarov, O. G. Schmidt, and Y. Gaididei,
   “Out-of-surface vortices in spherical shells,”
   *Physical Review B* **85**, 144433 (2012),
   [doi:10.1103/PhysRevB.85.144433](https://doi.org/10.1103/PhysRevB.85.144433).
6. V. P. Kravchuk, U. K. Rößler, O. M. Volkov, D. D. Sheka, J. van den Brink,
   D. Makarov, H. Fuchs, H. Fangohr, and Y. Gaididei,
   “Topologically stable magnetization states on a spherical shell: Curvature-stabilized skyrmions,”
   *Physical Review B* **94**, 144402 (2016),
   [doi:10.1103/PhysRevB.94.144402](https://doi.org/10.1103/PhysRevB.94.144402).
7. J. A. Otálora, M. Yan, H. Schultheiss, R. Hertel, and A. Kákay,
   “Curvature-Induced Asymmetric Spin-Wave Dispersion,”
   *Physical Review Letters* **117**, 227203 (2016),
   [doi:10.1103/PhysRevLett.117.227203](https://doi.org/10.1103/PhysRevLett.117.227203).
8. R. A. Gallardo, P. Alvarado-Seguel, and P. Landeros,
   “Curvilinear spin-wave dynamics beyond the thin-shell approximation: Magnetic nanotubes as a case study,”
   *Physical Review B* **105**, 104435 (2022),
   [doi:10.1103/PhysRevB.105.104435](https://doi.org/10.1103/PhysRevB.105.104435).
9. B. A. Mimica-Figari, P. Landeros, and R. A. Gallardo,
   “Dzyaloshinskii-Moriya interaction and dipole-exchange curvature effects on the spin-wave spectra of magnetic nanotubes,”
   *Physical Review B* **112**, 024421 (2025),
   [doi:10.1103/8b55-79md](https://doi.org/10.1103/8b55-79md).
10. B. Mimica-Figari, F. Brevis, D. Cortés-Ortuño, R. A. Gallardo, and P. Landeros,
    “Asymmetric reversal and quantized helical modes in ultrathin magnetic nanotubes with interfacial Dzyaloshinskii-Moriya interaction,”
    *Physical Review B* **114**, 034408 (2026),
    [doi:10.1103/gwp3-19n5](https://doi.org/10.1103/gwp3-19n5).
11. S. Rohart and A. Thiaville,
    “Skyrmion confinement in ultrathin film nanostructures in the presence of Dzyaloshinskii-Moriya interaction,”
    *Physical Review B* **88**, 184422 (2013),
    [doi:10.1103/PhysRevB.88.184422](https://doi.org/10.1103/PhysRevB.88.184422).
12. J. Mulkers, B. Van Waeyenberge, and M. V. Milošević,
    “Effects of spatially engineered Dzyaloshinskii-Moriya interaction in ferromagnetic films,”
    *Physical Review B* **95**, 144401 (2017),
    [doi:10.1103/PhysRevB.95.144401](https://doi.org/10.1103/PhysRevB.95.144401).
13. C. J. García-Cervera and Z. Gimbutas,
    “Accurate numerical methods for micromagnetics simulations with general geometries,”
    *Journal of Computational Physics* **184**, 37–52 (2003),
    [doi:10.1016/S0021-9991(02)00014-1](https://doi.org/10.1016/S0021-9991(02)00014-1).
14. M. J. Donahue and R. D. McMichael,
    “Micromagnetics on Curved Geometries Using Rectangular Cells: Error Correction and Analysis,”
    *IEEE Transactions on Magnetics* **43**, 2878–2880 (2007),
    [doi:10.1109/TMAG.2007.892865](https://doi.org/10.1109/TMAG.2007.892865).

(curvilinear-source-code-index)=
## Source-code index

| Contract / equation | Repository path | Stable symbol | Responsibility | Lane | Evidence |
|---|---|---|---|---|---|
| Python `InterfacialDMI` | `packages/fullmag-py/src/fullmag/model/energy.py` | `class InterfacialDMI` | public validation and `ProblemIR` lowering for uniform or curvilinear `interface_normal` | shared | `implemented_source_test` |
| Python `Material` | `packages/fullmag-py/src/fullmag/model/structure.py` | `class Material` | base `Ku1`, `Ku2`, `anisU` (tuple or `MaterialParameterField`), and `Dind` owner | shared | `implemented_source_test` |
| `fm.fields.surface_normal` | `packages/fullmag-py/src/fullmag/fields.py` | `surface_normal` | geometry-driven surface-normal descriptor constructor (`polarity`, `source`) | shared | `implemented_source_test` |
| `fm.fields.sampled` | `packages/fullmag-py/src/fullmag/fields.py` | `sampled` | 3-component sampled vector asset constructor | shared | `implemented_source_test` |
| `fm.fields.vector_function` | `packages/fullmag-py/src/fullmag/model/field_function.py` | `vector_function` | 3-component `field_expr.v1` analytic vector-field constructor | shared | `implemented_source_test` |
| IR `EnergyTermIR` | `crates/fullmag-ir/src/study.rs` | `EnergyTermIR` | canonical `interfacial_dmi` serialization (`interface_normal` and `interface_normal_field`) | shared | `implemented_source_test` |
| IR `MaterialIR` | `crates/fullmag-ir/src/model.rs` | `MaterialIR` | scalar and spatial anisotropy/DMI material record | shared | `implemented_source_test` |
| FDM plan material IR | `crates/fullmag-ir/src/plan.rs` | `FdmMaterialIR` | per-cell `anisotropy_axis_field` and `dmi_vector_field` buffers | FDM CPU/GPU | `implemented_source_test` |
| FEM plan IR | `crates/fullmag-ir/src/plan.rs` | `FemPlanIR` | P1 nodal `anisotropy_axis_field`, `dind_field`, and `dmi_normal_field` buffers | FEM CPU/GPU | `implemented_source_test` |
| FDM cut-cell IR | `crates/fullmag-ir/src/plan.rs` | `BoundaryGeometryIR` | sub-cell volume fractions $\vartheta_i$ and vacuum-isolated face apertures $f_{i\to j}$ | FDM CPU/GPU | `implemented_source_test` |
| Four-tier normal pipeline | `crates/fullmag-plan/src/surface_normal.rs` | `resolve_surface_normal_points` | `analytic_sdf`, `cad_brep`, `mesh_harmonic`, and explicit vector field evaluation with `degenerate_normal_field` guard | FDM/FEM | `implemented_source_test` |
| Curved SDF primitives | `crates/fullmag-plan/src/surface_normal.rs` | `build_curved_sdf_for_shape` | analytic signed-distance closures for curved primitives and CSG shells | FDM | `implemented_source_test` |
| FDM DMI normal gate | `crates/fullmag-plan/src/fdm.rs` | `fdm_supports_interfacial_dmi_normal` | uniform $+\hat{\mathbf z}$ fast path vs. Bond-Moriya lowering and FP32 fail-closed gate | FDM CPU/GPU | `implemented_source_test` |
| FEM DMI normal resolution | `crates/fullmag-plan/src/fem.rs` | `resolve_interfacial_dmi_normal` | uniform normal or nodal `dmi_normal_field` planning | FEM CPU/GPU | `implemented_source_test` |
| Spatial vector evaluator | `crates/fullmag-plan/src/material.rs` | `resolve_spatial_vector_parameter_for_owners` | cell/node 3-vector evaluation and unit normalization | FDM/FEM | `implemented_source_test` |
| Cut-cell SDF quadrature | `crates/fullmag-plan/src/boundary_geometry.rs` | `compute_boundary_geometry` | sub-cell $\vartheta_i$ and symmetric vacuum-isolated $f_{i\to j}$ computation | FDM | `implemented_source_test` |
| FDM CPU Bond-Moriya | `crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs` | `interfacial_dmi_field` | $+\hat{\mathbf z}$ stencil and conservative Bond-Moriya Eq. {eq}`eq-pub-curv-fdm-energy-field` | FDM CPU | `implemented_source_test` |
| FDM GPU Bond-Moriya | `backends/fdm/gpu/cuda/interactions/dmi_bond_moriya.cuh` | `bond_moriya_dmi_residual_fp64` | FP64 CUDA Bond-Moriya residual across single-grid, multilayer, `EDEN_DMI`, and PGBB | FDM GPU FP64 | `verified_gpu_runtime` |
| FDM GPU runtime contract | `backends/fdm/tests/curvilinear_dmi_cuda_runtime.cpp` | `main` | RTX 4080 SUPER + `compute-sanitizer` (`0 errors`) Bond-Moriya & FP32 fail-closed test | FDM GPU FP64 | `verified_gpu_runtime` |
| FDM CPU PMA | `crates/fullmag-engine/src/fdm/cpu/fields/anisotropy.rs` | `PreparedUniaxialAnisotropy` | per-cell Eq. {eq}`eq-pub-curv-uniaxial-field` evaluation | FDM CPU | `implemented_source_test` |
| FDM GPU PMA (single-grid) | `backends/fdm/gpu/cuda/interactions/demag_fp64.cu` | `anisotropy_field_fp64_kernel` | FP64 CUDA per-cell SoA `anis_u{x,y,z}` kernel | FDM GPU FP64 | `implemented_source_contract` |
| FDM GPU PMA (multilayer) | `backends/fdm/gpu/cuda/interactions/multilayer_anisotropy.cu` | `multilayer_anisotropy_field_kernel` | FP64 CUDA multilayer SoA `anis_u{x,y,z}` kernel | FDM GPU FP64 | `implemented_source_contract` |
| FDM GPU T0+ exchange | `backends/fdm/gpu/cuda/interactions/exchange_t0_fp64.cu` | `exchange_field_t0_fp64_kernel` | aperture- and volume-fraction-weighted Eq. {eq}`eq-pub-curv-3d-exchange` kernel | FDM GPU FP64 | `implemented_source_contract` |
| FEM DMI weak residual | `backends/fem/src/dmi_weak_residual.cpp` | `dmi_accumulate_interfacial_residual` | direct quadrature assembly of Eq. {eq}`eq-pub-curv-idmi-first-variation` | FEM CPU/GPU | `implemented_source_test` |
| FEM DMI normal setter | `backends/fem/cpu/mfem/interactions/dmi.cpp` | `set_dmi_interface_normal_field` | nodal `dmi_normal_field` validation, normalization, and CSR cache invalidation | FEM CPU/GPU | `implemented_source_test` |
| FEM CPU PMA | `backends/fem/cpu/mfem/interactions/anisotropy_uniaxial.cpp` | `compute_uniaxial_anisotropy_field` | P1 nodal spatially varying uniaxial anisotropy field and lumped energy | FEM CPU | `implemented_source_test` |
| FEM CPU DMI CSR runner | `backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp` | `compute_interfacial_dmi_field` | CSR SpMV execution, `dmi_normal_field` fingerprint, and quadrature fallback | FEM CPU | `implemented_source_test` |
| FEM boundary surface normals | `backends/fem/cpu/mfem/interactions/demag_fem_bem_surface.cpp` | `build_demag_boundary_surface` | oriented outward unit normals on `tri3` boundary faces | FEM CPU/GPU | `implemented_source_test` |
| FEM GPU PMA | `backends/fem/gpu/cuda/interactions/anisotropy/anisotropy_kernels.cu` | `uniaxial_anisotropy_field_energy_blocks_kernel` | FP64 CUDA nodal anisotropy axis evaluation and block energy reduction | FEM GPU FP64 | `implemented_source_contract` |
| FEM CSR DMI builder | `backends/fem/gpu/cuda/interactions/dmi/dmi_csr_operator.cpp` | `build_gpu_dmi_csr_from_mfem` | quadrature CSR edge assembly Eq. {eq}`eq-pub-curv-fem-csr-edge-vector` (`order=2` `tet4`, `order=3` `prism6`/`pyramid5`/`hex8`) | FEM CPU/GPU | `verified_gpu_runtime` |
| FEM GPU CSR SpMV kernel | `backends/fem/gpu/cuda/interactions/dmi/dmi_csr_kernels.cu` | `dmi_csr_field_energy_kernel` | unchanged GPU CSR Eq. {eq}`eq-pub-curv-fem-csr-runtime` kernel | FEM GPU FP64 | `verified_gpu_runtime` |
| FEM CPU/GPU contract test | `backends/fem/tests/curvilinear_dmi_contract.cpp` | `make_prism6_spherical_shell` | MFEM CPU + RTX 4080 SUPER GPU (`0 errors`) 964-node `prism6` shell & parity test | FEM CPU/GPU | `verified_gpu_runtime` |
| Control Room curvilinear UI | `apps/control-room/src/modules/inspector/inspectors/objects/curvilinearNormalField.ts` | `function parseCurvilinearVectorField` | canonical Inspector draft parser/serializer/validator for curvilinear normal fields | Control Room | `implemented_source_test` |
| Analytics reference suite | `scripts/test_curvilinear_geometries_physics_analytics.py` | `fdm_curvilinear_bond_moriya_field_and_energy` | SymPy proofs, Bond-Moriya, FEM CSR, arc BVP, and nanotube benchmarks | validation | `implemented_source_test` |
