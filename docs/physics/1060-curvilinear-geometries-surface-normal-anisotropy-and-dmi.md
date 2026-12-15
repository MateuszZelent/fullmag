# Geometrie krzywoliniowe: anizotropia normalna do powierzchni, krzywoliniowe interfejsowe DMI oraz dyskretyzacja FDM i FEM

- Status: `implemented` we wszystkich czterech ścieżkach (`FDM CPU`, `FDM GPU` FP64, `FEM CPU`, `FEM GPU` FP64), w Python DSL, `ProblemIR`, plannerze oraz Control Room UI; natywne testy kontraktowe CPU i GPU zweryfikowane na `NVIDIA GeForce RTX 4080 SUPER` z `compute-sanitizer --tool memcheck` (`0 errors`); pełna wieloskalowa kwalifikacja release pozostaje oddzielną bramką
- Owners: Fullmag physics, FDM, and FEM backend teams
- Last updated: 2026-12-16
- Audited source revision: `244d4ac1c161300572bf958f9a4bcfa3c4d38341`
- Related physics notes:
  - `docs/physics/0104-material-regions-parameter-fields-and-interface-couplings.md`
  - `docs/physics/0105-fem-meshing-production-acceptance.md`
  - `docs/physics/0161-shared-curved-waveguide-geometries.md`
  - `docs/physics/0402-uniaxial-anisotropy.md`
  - `docs/physics/0404-interfacial-dmi.md`
  - `docs/physics/0406-rotated-interfacial-dmi.md`
  - `docs/physics/0550-fdm-sub-cell-staircase-correction.md`
  - `docs/physics/0571-uniaxial-ku2-and-cubic-anisotropy-contract.md`
  - `docs/physics/1001-fem-gpu-pure-prism-p2-and-csr-dmi.md`
  - `docs/physics/1010-mtj-multilayer-stack-interlayer-exchange-and-exchange-bias.md`
- Related audit:
  - `docs/audits/2026-12-15-curvilinear-geometries-audit-and-report.md`

(problem-statement)=
## 1. Problem fizyczny i motywacja

W płaskich cienkich warstwach magnetycznych wyróżniony kierunek łamania symetrii
inwersji strukturalnej (np. na granicy metal ciężki / ferromagnetyk Pt/Co/AlO$_x$
lub W/CoFeB/MgO) oraz oś anizotropii prostopadłej (PMA) pokrywają się z globalną
osią kartezjańską $+\hat{\mathbf z} = (0,0,1)^\mathsf T$. Na zakrzywionych
powłokach, nanorurkach, czaszach sferycznych, kopułach, torusach, pofalowanych
falowodach (`SinWaveguide`, `ArchWaveguide`) i trójwymiarowych nanostrukturach
CAD/STL lokalny układ materiałowy obraca się z punktem $\mathbf r \in \Omega_m$
wraz z jednostkową normalną do powierzchni środkowej lub interfejsu
$\hat{\mathbf n}(\mathbf r) \in S^2$.

Zastąpienie lokalnej normalnej $\hat{\mathbf n}(\mathbf r)$ globalnym wektorem
$+\hat{\mathbf z}$ prowadzi do jakościowo błędnego modelu fizycznego:

1. **Utrata i zniekształcenie PMA.** Na cienkiej powłoce sferycznej w stanie
   radialnego jeża ($\mathbf m = \pm\hat{\mathbf e}_r$) stała oś
   $\mathbf u = \hat{\mathbf z}$ daje średnią po sferze
   $\langle (\mathbf m\cdot\hat{\mathbf z})^2\rangle_{S^2} = 1/3$ oraz
   $\langle (\mathbf m\cdot\hat{\mathbf z})^4\rangle_{S^2} = 1/5$, gubiąc ponad
   $2/3$ energii anizotropii jednoosiowej i sztucznie wymuszając łatwy równik lub
   bieguny zamiast jednorodnej anizotropii normalnej do powłoki.
2. **Wyzerowanie lub fałszywa asymetria interfejsowego DMI.** Dla tego samego
   stanu radialnego $\mathbf m = \pm\hat{\mathbf e}_r$ na sferze o promieniu $R$
   i grubości $h \ll R$ fizyczne interfejsowe DMI o symetrii $C_{nv}$ z lokalną
   normalną $\hat{\mathbf n}(\mathbf r) = \hat{\mathbf e}_r(\mathbf r)$ wnosi
   niezerową energię selekcji chiralnej $E_{\mathrm i} = +8\pi R h D$, podczas
   gdy model płaski $\hat{\mathbf n} = \hat{\mathbf z}$ całkuje się po półkuli
   północnej i południowej dokładnie do zera ($E_{\mathrm i}^{(z)} = 0$). Na
   łuku kołowym w płaszczyźnie $(x, y)$ o rozpiętości $90^\circ$ ($R = 40\,\mathrm{nm}$,
   $h = 4\,\mathrm{nm}$, gdzie odpowiednikiem płaskiego założenia jest zamrożenie
   osi w kierunku normalnej wierzchołkowej $+\hat{\mathbf e}_x$) założenie stałej
   osi generuje błąd średniokwadratowy profilu równowagi równy
   $0.435\,\mathrm{rad}$ ($24.9^\circ$).
3. **Ryzyko podwójnego liczenia geometrycznych efektów krzywizny wymiany.** W
   teorii mikromagnetyzmu krzywoliniowego (Gaididei, Kravchuk i Sheka 2014;
   Sheka, Kravchuk i Gaididei 2015; Streubel i in. 2016) zapisanie zwykłej
   izotropowej wymiany Heisenberga w ruchomej bazie stycznej–normalnej Darboux
   $(\hat{\mathbf e}_1, \hat{\mathbf e}_2, \hat{\mathbf n})$ wyprowadza dwa
   efektywne człony geometryczne: **anizotropię indukowaną krzywizną** oraz
   **geometryczne DMI indukowane krzywizną**. Ponieważ wszystkie cztery ścieżki
   Fullmaga (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`) przechowują wektor
   $\mathbf m(\mathbf r) = (m_x, m_y, m_z)^\mathsf T$ w globalnej bazie
   kartezjańskiej $\mathbb R^3$, trójwymiarowa energia wymiany
   $A|\nabla\mathbf m|^2$ **zawiera już te oba geometryczne człony wymiany w
   sposób dokładny**. Ręczne dodanie członów Gaidideia–Sheki do 3D solvera
   kartezjańskiego podwoiłoby ich wartość.
4. **Pułapki rachunku wariacyjnego i dyskretyzacji przy $\nabla\hat{\mathbf n}\neq\mathbf 0$.**
   Przegląd istniejących kodów mikromagnetycznych (`docs/audits/2026-12-15-curvilinear-geometries-audit-and-report.md`)
   wykazał, że żaden z 9 zbadanych solverów referencyjnych nie realizuje
   jednocześnie poprawnego rachunku wariacyjnego i zakrzywionych warunków
   brzegowych dla 3D krzywoliniowego iDMI:
   - zamrożenie $\mathbf d(\mathbf r) = D(\mathbf r)\hat{\mathbf n}(\mathbf r)$
     przed różnicami skończonymi (jak w `BORIS` `viDMExchange`) niszczy
     samosprzężoność operatora i pomija człon rotacji
     $\mathbf m\times(\nabla\times\mathbf d)$;
   - użycie średniej harmonicznej `2*a*b/(a+b)` dla składowych wektora
     $\mathbf d(\mathbf r)$ na więziach (jak w `mumax+` `DmiTensor` oraz
     `magnum.np` `DMIField`) powoduje osobliwość biegunową $\pm\infty$ przy
     każdej zmianie znaku składowej $n_x, n_y, n_z$ na zakrzywionej powłoce;
   - umieszczenie zmiennego $\hat{\mathbf n}(\mathbf r)$ wewnątrz pochodnej
     $\mathbf m\cdot\nabla(\mathbf m\cdot\hat{\mathbf n})$ (jak w `TetraX`
     `InterfacialDMI`) wstrzykuje niefizyczną, nieparzystą względem znaku $D$
     anizotropię kwadratową $-D\,\mathbf m\cdot(\mathbf W\mathbf m)$ (gdzie
     $\mathbf W = \nabla_{\mathcal S}\hat{\mathbf n}$ jest operatorem kształtu
     Weingartena), dającą niezerowy moment na jednorodnie namagnesowanym
     ferromagnetyku $\mathbf m = \mathrm{const}$ i zerującą energię iDMI stanu
     wirowego na nanorurce.

Niniejsza nota definiuje jednolity, wolny od tych błędów kontrakt fizyczny,
wariacyjny i numeryczny dla geometrii krzywoliniowych w Fullmagu.

(governing-equations)=
## 2. Równania rządzące i rachunek wariacyjny

### 2.1 Rozdział geometrycznych efektów wymiany od materiałowych oddziaływań spin–orbita

Niech $\Omega_m \subset \mathbb R^3$ oznacza domenę magnetyczną ze zredukowaną
magnetyzacją $\mathbf m : \Omega_m \to S^2$, $|\mathbf m| = 1$, i magnetyzacją
fizyczną $\mathbf M(\mathbf r) = M_s(\mathbf r)\mathbf m(\mathbf r)$.
Izotropowa energia wymiany w globalnych współrzędnych kartezjańskich ma postać

```{math}
:label: eq-curv-3d-exchange
E_{\mathrm{ex}}[\mathbf m]
= \int_{\Omega_m} A(\mathbf r)\sum_{a\in\{x,y,z\}} |\nabla m_a|^2\,\mathrm dV.
```

Dla cienkiej powłoki zakrzywionej o powierzchni środkowej $\mathcal S$, grubości
$h \ll R_{\min}$ i ortonormalnym reperze Darboux
$\{\hat{\mathbf e}_1(\mathbf r), \hat{\mathbf e}_2(\mathbf r), \hat{\mathbf n}(\mathbf r)\}$
($\hat{\mathbf n} = \hat{\mathbf e}_1 \times \hat{\mathbf e}_2$) rozkład
$\mathbf m = m_1\hat{\mathbf e}_1 + m_2\hat{\mathbf e}_2 + m_n\hat{\mathbf n}$
przy $\partial_n\mathbf m = \mathbf 0$ przekształca kartezjańską gęstość
$\sum_a |\nabla m_a|^2$ tożsamościowo w funkcjonał Gaidideia–Kravchuka–Sheki. W
szczególności na powłoce cylindrycznej o promieniu $\rho$ w bazie
$(\hat{\mathbf e}_\rho, \hat{\mathbf e}_\varphi, \hat{\mathbf e}_z)$ zachodzi
dokładna tożsamość algebraiczna

```{math}
:label: eq-curv-exchange-darboux-cylinder
\sum_{a\in\{x,y,z\}} |\nabla m_a|^2
= (\partial_z m_\rho)^2 + (\partial_z m_\varphi)^2 + (\partial_z m_z)^2
+ \frac{(\partial_\varphi m_\rho)^2 + (\partial_\varphi m_\varphi)^2 + (\partial_\varphi m_z)^2}{\rho^2}
+ \frac{m_\rho^2 + m_\varphi^2}{\rho^2}
+ \frac{2(m_\rho\partial_\varphi m_\varphi - m_\varphi\partial_\varphi m_\rho)}{\rho^2}.
```

Przedostatni wyraz $\rho^{-2}(m_\rho^2 + m_\varphi^2) = \rho^{-2}(1 - m_z^2)$ to
geometryczna anizotropia wymiany faworyzująca oś generatora cylindra $\hat{\mathbf e}_z$,
natomiast ostatni wyraz $2\rho^{-2}(m_\rho\partial_\varphi m_\varphi - m_\varphi\partial_\varphi m_\rho)$
to geometryczny niezmiennik Lifshitza indukowany krzywizną. Ponieważ równanie
{eq}`eq-curv-3d-exchange` zawiera już oba te wyrazy bez osobliwości
współrzędnych biegunowych, **w solverach 3D FDM i 3D FEM Fullmaga operator
wymiany nie jest uzupełniany o dodatkowe człony krzywiznowe**. Jawnej rotacji
lokalnego układu odniesienia wymagają wyłącznie oddziaływania związane z siecią
krystaliczną i sprzężeniem spin–orbita interfejsu (anizotropia oraz DMI).

### 2.2 Krzywoliniowa anizotropia jednoosiowa (normalna/styczna), powierzchniowa i kubiczna

Dla przestrzennie zmiennego pola jednostkowej osi jednoosiowej
$\mathbf u(\mathbf r) \in S^2$ ($\|\mathbf u(\mathbf r)\| = 1$; dla krzywoliniowego
PMA normalnego do powierzchni $\mathbf u(\mathbf r) = \hat{\mathbf n}(\mathbf r)$)
energia objętościowej anizotropii jednoosiowej w konwencji cosinusowej Fullmaga
(`0571`) oraz odpowiadające jej lokalne pole efektywne wynoszą

```{math}
:label: eq-curv-uniaxial-energy
E_{\mathrm{uni}}[\mathbf m]
= \int_{\Omega_m} \left[
-K_{u1}(\mathbf r)\,\bigl(\mathbf m(\mathbf r)\cdot\mathbf u(\mathbf r)\bigr)^2
-K_{u2}(\mathbf r)\,\bigl(\mathbf m(\mathbf r)\cdot\mathbf u(\mathbf r)\bigr)^4
\right]\mathrm dV,
```

```{math}
:label: eq-curv-uniaxial-field
\mathbf H_{\mathrm{uni}}(\mathbf r)
= \frac{2 K_{u1}(\mathbf r)\,\bigl(\mathbf m\cdot\mathbf u(\mathbf r)\bigr)
+ 4 K_{u2}(\mathbf r)\,\bigl(\mathbf m\cdot\mathbf u(\mathbf r)\bigr)^3}
{\mu_0 M_s(\mathbf r)}\,\mathbf u(\mathbf r).
```

Dla anizotropii czysto powierzchniowej (Néelowska iPMA / VCMA na zakrzywionym
interfejsie $\Gamma_{\mathrm{int}} \subset \partial\Omega_m$ o lokalnej
zewnętrznej normalnej geometrycznej $\hat{\mathbf n}_\Gamma(\mathbf r)$ i gęstości
energii powierzchniowej $K_i(\mathbf r)$ w $\mathrm{J\,m^{-2}}$) energia ma
postać całki po zakrzywionej powierzchni

```{math}
:label: eq-curv-surface-ipma-energy
E_{\mathrm{iPMA}}[\mathbf m]
= -\int_{\Gamma_{\mathrm{int}}} K_i(\mathbf r)\,
\bigl(\mathbf m(\mathbf r)\cdot\hat{\mathbf n}_\Gamma(\mathbf r)\bigr)^2\,\mathrm dS.
```

Dla polikrystalicznych lub epitaksjalnie wygiętych warstw kubicznych lokalna
prawoskrętna triada ortonormalna
$\{\mathbf c_1(\mathbf r), \mathbf c_2(\mathbf r), \mathbf c_3(\mathbf r)\} \in SO(3)$
($\mathbf c_3 = \mathbf c_1 \times \mathbf c_2$, np. $\mathbf c_3(\mathbf r) = \hat{\mathbf n}(\mathbf r)$
dla wzrostu $[001]$ normalnego do podłoża) definiuje rzuty kierunkowe
$m_{(k)}(\mathbf r) = \mathbf m(\mathbf r)\cdot\mathbf c_k(\mathbf r)$ oraz
niezmiennik $\sigma = m_{(1)}^2 m_{(2)}^2 + m_{(2)}^2 m_{(3)}^2 + m_{(3)}^2 m_{(1)}^2$,
z polem $\mathbf H_{\mathrm{cub}}(\mathbf r) = -(\mu_0 M_s(\mathbf r))^{-1}\sum_{k=1}^3 (\partial e_{\mathrm{cub}}/\partial m_{(k)})\,\mathbf c_k(\mathbf r)$.

### 2.3 Krzywoliniowe interfejsowe DMI ($C_{nv}$): wyprowadzenie mikroskopowe i odrzucenie Formy B

W mikroskopowym modelu Ferta–Levy’ego na zakrzywionej powierzchni interfejsu
wektor Moriyi na wiązaniu między sąsiednimi momentami w punktach $\mathbf r_i$
oraz $\mathbf r_j = \mathbf r_i + \delta\mathbf r_{ij}$ jest prostopadły do
wiązania oraz do lokalnej normalnej interfejsu:
$\mathbf D_{ij}^{\mathrm{atom}} \propto \delta\mathbf r_{ij} \times \hat{\mathbf n}_{ij}$.
Suma mikroskopowa $\sum_{\langle i,j\rangle} \mathbf D_{ij}^{\mathrm{atom}}\cdot(\mathbf S_j \times \mathbf S_i)$
musi zerować się tożsamościowo dla każdego stanu o globalnie równoległych spinach
$\mathbf m(\mathbf r) = \mathbf m_0 = \mathrm{const}$ ($\nabla\mathbf m \equiv \mathbf 0$).
Przejście do granicy kontinuum z wektorowym polem interfejsowego DMI

```{math}
:label: eq-curv-dmi-vector-def
\mathbf d(\mathbf r) = D(\mathbf r)\,\hat{\mathbf n}(\mathbf r)
```

prowadzi jednoznacznie do **kanonicznej gęstości Lifshitza (Forma A)**:

```{math}
:label: eq-curv-idmi-lifshitz-energy
E_{\mathrm i}[\mathbf m]
= \int_{\Omega_m} w_{\mathrm i}(\mathbf m, \nabla\mathbf m; \mathbf d)\,\mathrm dV,
\qquad
w_{\mathrm i}(\mathbf m, \nabla\mathbf m; \mathbf d)
= \mathbf d(\mathbf r)\cdot\Bigl[
\mathbf m(\nabla\cdot\mathbf m) - (\mathbf m\cdot\nabla)\mathbf m
\Bigr].
```

W zapisie składowym ($a,b \in \{x,y,z\}$) gęstość ta jest liniową kombinacją
antysymetrycznych niezmienników Lifshitza $L_{ab}^{(b)} = m_a\partial_b m_b - m_b\partial_b m_a$:
$w_{\mathrm i} = \sum_{a,b} d_a(\mathbf r)\,L_{ab}^{(b)}$.

> **Zakaz stosowania Formy B przy $\nabla\hat{\mathbf n} \neq \mathbf 0$.**
> W literaturze dla płaskich warstw ($\nabla\hat{\mathbf n} = \mathbf 0$) często
> zapisuje się równoważnie $w_{\mathrm i}^{(B)} = D[(\mathbf m\cdot\hat{\mathbf n})(\nabla\cdot\mathbf m) - \mathbf m\cdot\nabla(\mathbf m\cdot\hat{\mathbf n})]$
> (por. równanie `eq-interfacial-dmi-density` w `0404-interfacial-dmi.md`). Gdy
> jednak $\hat{\mathbf n}(\mathbf r)$ zależy od położenia, reguła Leibniza daje:

```{math}
:label: eq-curv-form-b-spurious-anisotropy
w_{\mathrm i}^{(B)}(\mathbf r) - w_{\mathrm i}(\mathbf r)
= -D(\mathbf r)\,\mathbf m\cdot\bigl[(\mathbf m\cdot\nabla)\hat{\mathbf n}(\mathbf r)\bigr].
```

> Na sferze o promieniu $R$ ($\hat{\mathbf n} = \hat{\mathbf e}_r$,
> $\partial_a n_b = R^{-1}(\delta_{ab} - n_a n_b)$) różnica ta wynosi
> $-\frac{D}{R}(1 - m_r^2)$: jest to **niefizyczna anizotropia jednoosiowa**
> zmieniająca znak przy odwróceniu chiralności $D \to -D$, nieznikająca dla
> jednorodnego stanu $\mathbf m = \hat{\mathbf e}_x$ ($\langle w_{\mathrm i}^{(B)}\rangle = -D/(2R)$
> na cylindrze) i błędnie zerująca gęstość energii DMI azymutalnego stanu
> wirowego $\mathbf m = \hat{\mathbf e}_\varphi$ na nanorurce (gdzie fizyczna
> wartość z równania {eq}`eq-curv-idmi-lifshitz-energy` wynosi $+D/R$). W
> Fullmagu przy zmiennym $\hat{\mathbf n}(\mathbf r)$ jedyną dopuszczalną
> definicją energii jest równanie {eq}`eq-curv-idmi-lifshitz-energy`.

### 2.4 Pierwsza wariacja, silna postać pola z członem $\nabla\times\mathbf d$ oraz zakrzywiony warunek brzegowy

Dokładna pierwsza wariacja funkcjonału {eq}`eq-curv-idmi-lifshitz-energy` w
kierunku dopuszczalnego pola testowego $\mathbf v$ (składana bezpośrednio w FEM
bez całkowania przez części) wynosi

```{math}
:label: eq-curv-idmi-first-variation
\delta E_{\mathrm i}[\mathbf m; \mathbf v]
= \int_{\Omega_m} \Bigl\{
\bigl[\mathbf d(\mathbf r)\,(\nabla\cdot\mathbf m)
- (\nabla\mathbf m)^{\mathsf T}\mathbf d(\mathbf r)\bigr]\cdot\mathbf v
+ \bigl[(\mathbf m\cdot\mathbf d(\mathbf r))\,I
- \mathbf d(\mathbf r)\otimes\mathbf m\bigr] : \nabla\mathbf v
\Bigr\}\,\mathrm dV,
```

gdzie $(\nabla\mathbf m)_{ab} = \partial_b m_a$ oraz $A:B = \sum_{a,b} A_{ab} B_{ab}$.
Całkowanie drugiego członu przez części przy dowolnym gładkim polu
$\mathbf d(\mathbf r) = D(\mathbf r)\hat{\mathbf n}(\mathbf r)$ daje tożsamość
dywergencyjną (udowodnioną symbolicznie w `TestCurvilinearVariationalCalculusSymPy`):

```{math}
:label: eq-curv-idmi-ibp
\delta E_{\mathrm i}[\mathbf m; \mathbf v]
= \int_{\Omega_m} \Bigl\{
2\bigl[\mathbf d(\nabla\cdot\mathbf m) - (\nabla\mathbf m)^{\mathsf T}\mathbf d\bigr]
- \mathbf m\times(\nabla\times\mathbf d)
\Bigr\}\cdot\mathbf v\,\mathrm dV
+ \int_{\partial\Omega_m} \Bigl[(\mathbf d\times\boldsymbol\nu)\times\mathbf m\Bigr]\cdot\mathbf v\,\mathrm dS.
```

Z równania {eq}`eq-curv-idmi-ibp` wynikają dwa fundamentalne prawa dla każdego
solvera krzywoliniowego:

1. **Silna postać objętościowego pola efektywnego**
   $\mathbf H_{\mathrm i} = -(\mu_0 M_s)^{-1}\delta E_{\mathrm i}/\delta\mathbf m$:

```{math}
:label: eq-curv-idmi-strong-field
\mathbf H_{\mathrm i}(\mathbf r)
= \frac{2}{\mu_0 M_s(\mathbf r)}\Bigl[
(\nabla\mathbf m)^{\mathsf T}\mathbf d(\mathbf r)
- (\nabla\cdot\mathbf m)\,\mathbf d(\mathbf r)
\Bigr]
+ \frac{1}{\mu_0 M_s(\mathbf r)}\,
\mathbf m(\mathbf r)\times\bigl(\nabla\times\mathbf d(\mathbf r)\bigr).
```

   Ponieważ $\nabla\times\mathbf d = (\nabla D)\times\hat{\mathbf n} + D(\nabla\times\hat{\mathbf n})$:
   - dla jednorodnego $D$ na powłoce będącej powierzchnią ekwidystantną funkcji
     odległości ze znakiem $\Phi(\mathbf r)$ ($\hat{\mathbf n} = \nabla\Phi$,
     $|\nabla\Phi| = 1$) zachodzi $\nabla\times\hat{\mathbf n} \equiv \mathbf 0$,
     więc człon rotacji znika dokładnie (w przeciwieństwie do naiwnego wzoru z
     $\nabla(\mathbf m\cdot\hat{\mathbf n})$, który wprowadza błędny wyraz
     $+\frac{2D}{\mu_0 M_s}(\nabla\hat{\mathbf n})^{\mathsf T}\mathbf m \neq \mathbf 0$);
   - gdy $D(\mathbf r)$ zmienia się stycznie wzdłuż powłoki ($\nabla_\parallel D \neq \mathbf 0$,
     uogólnienie warunku Mulkersa i in. 2017 na zakrzywione powierzchnie) albo
     gdy pole osi $\hat{\mathbf n}(\mathbf r)$ ma skręcenie ($\nabla\times\hat{\mathbf n} \neq \mathbf 0$,
     np. wstęga helikoidalna), człon $\mathbf m\times(\nabla\times\mathbf d)$ jest
     niezerowy i **niezbędny do zachowania samosprzężoności operatora oraz zasady
     zachowania energii w nietłumionym równaniu LLG**.

2. **Naturalny warunek brzegowy Roharta–Thiaville’a na zakrzywionym brzegu $\partial\Omega_m$**
   (w połączeniu z wymianą {eq}`eq-curv-3d-exchange`, gdzie należy ściśle
   odróżniać **normalną symetrii interfejsu $\hat{\mathbf n}(\mathbf r)$** od
   **zewnętrznej normalnej geometrycznej brzegu domeny $\boldsymbol\nu(\mathbf r)$**):

```{math}
:label: eq-curv-idmi-natural-bc
2 A(\mathbf r)\,\partial_{\boldsymbol\nu}\mathbf m
+ \bigl(\mathbf d(\mathbf r)\times\boldsymbol\nu(\mathbf r)\bigr)\times\mathbf m
= \mathbf 0
\qquad \text{na }\partial\Omega_m.
```

   Na górnej i dolnej ściance zakrzywionej powłoki, gdzie
   $\boldsymbol\nu(\mathbf r) = \pm\hat{\mathbf n}(\mathbf r)$, iloczyn wektorowy
   $\mathbf d\times\boldsymbol\nu = \mathbf 0$, więc warunek naturalny redukuje się
   do $\partial_{\boldsymbol\nu}\mathbf m = \mathbf 0$. Na otwartych krawędziach
   bocznych i ściętych czapach powłoki, gdzie $\boldsymbol\nu \perp \hat{\mathbf n}$
   (np. końce nanorurki lub brzegi zakrzywionego paska), wektor
   $\mathbf d\times\boldsymbol\nu$ jest styczny do krawędzi i wymusza chiralne
   pochylenie brzegowe $\partial_{\boldsymbol\nu}\mathbf m \neq \mathbf 0$.

### 2.5 Wzorce analityczne dla walidacji krzywoliniowej

1. **Powłoka sferyczna w stanie radialnego jeża ($\mathbf m = \pm\hat{\mathbf e}_r$).**
   Dla powłoki $r \in [R - h/2, R + h/2]$ o objętości
   $V_{\mathrm{shell}} = \frac{4\pi}{3}\bigl[(R+h/2)^3 - (R-h/2)^3\bigr]$,
   radialnej osi $\mathbf u = \hat{\mathbf n} = \hat{\mathbf e}_r$ i stałych
   $A, K_{u1}, K_{u2}, D$:

```{math}
:label: eq-curv-sphere-hedgehog-energies
E_{\mathrm{ex}}(\pm\hat{\mathbf e}_r) = 8\pi A h,
\qquad
E_{\mathrm{uni}}(\pm\hat{\mathbf e}_r) = -(K_{u1} + K_{u2})\,V_{\mathrm{shell}},
\qquad
E_{\mathrm i}(\pm\hat{\mathbf e}_r) = 8\pi R h D.
```

2. **Asymetria dyspersji fal spinowych w nanorurce cylindrycznej.**
   Dla cienkiej nanorurki o promieniu $R$ namagnesowanej osiowo
   $\mathbf m_0 = +\hat{\mathbf e}_z$ w polu $H_{0,z}\hat{\mathbf e}_z$, z
   radialną anizotropią $K_{u1}$ ($\mathbf u = \hat{\mathbf e}_\rho$) i radialnym
   iDMI ($\mathbf d = D\hat{\mathbf e}_\rho$), częstości kołowe modów
   $\propto \exp[i(m_{\mathrm{az}}\varphi + k_z z - \omega t)]$ spełniają

```{math}
:label: eq-curv-nanotube-dispersion-splitting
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

   gdzie $h_\varphi = \mu_0 M_s H_{0,z} + 2A\bigl(k_z^2 + (m_{\mathrm{az}}^2 + 1)/R^2\bigr) + 2D/R$
   oraz $h_\rho = h_\varphi - 2 K_{u1}$.

3. **Równowagowe pochylenie brzegowe na otwartym łuku cylindrycznym.**
   W granicy cienkiej powłoki $h/R \to 0$ bez pola demagnetyzacji, dla łuku
   $\varphi \in [-\Phi_0, +\Phi_0]$ o promieniu $R$ z magnetyzacją w płaszczyźnie
   $\mathbf m(\varphi) = \cos\Theta(\varphi)\hat{\mathbf e}_\rho + \sin\Theta(\varphi)\hat{\mathbf e}_\varphi$
   zagadnienie brzegowe Eulera–Lagrange’a ma postać (poprawka skończonej grubości
   3D powłoki jest rzędu $O((h/R)^2)$):

```{math}
:label: eq-curv-arc-bvp
\Theta''(\varphi) = \frac{K_{u1} R^2}{2 A}\sin\bigl(2\Theta(\varphi)\bigr),
\qquad
\Theta'(\pm\Phi_0) = -\left(1 + \frac{D R}{2 A}\right).
```

(symbols-and-si-units)=
## 3. Symbole i jednostki SI

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $\Omega_m$ | trójwymiarowa domena magnetyczna | $\mathrm{m^3}$ |
| $\partial\Omega_m$ | brzeg geometryczny domeny magnetycznej | $\mathrm{m^2}$ |
| $\Gamma_{\mathrm{int}}$ | zakrzywiona powierzchnia interfejsu magnetycznego | $\mathrm{m^2}$ |
| $\mathbf r$ | wektor położenia w globalnym układzie kartezjańskim | $\mathrm{m}$ |
| $\mathbf m$ | zredukowany jednostkowy wektor magnetyzacji | $1$ |
| $m_a$ | kartezjańska składowa magnetyzacji ($a\in\{x,y,z\}$) | $1$ |
| $m_\rho, m_\varphi, m_z$ | składowe $\mathbf m$ w cylindrycznej bazie Darboux | $1$ |
| $m_r$ | radialna składowa $\mathbf m$ w bazie sferycznej | $1$ |
| $\mathbf v$ | dopuszczalne pole wariacji / funkcja testowa FEM | $1$ |
| $M_s$ | namagnesowanie nasycenia | $\mathrm{A\,m^{-1}}$ |
| $\mu_0$ | przenikalność magnetyczna próżni | $\mathrm{N\,A^{-2}}$ |
| $\gamma_0$ | stosunek żyromagnetyczny $\mu_0|\gamma_e|$ | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $A$ | sztywność wymiany Heisenberga | $\mathrm{J\,m^{-1}}$ |
| $K_{u1}$ | stała anizotropii jednoosiowej drugiego rzędu | $\mathrm{J\,m^{-3}}$ |
| $K_{u2}$ | stała anizotropii jednoosiowej czwartego rzędu | $\mathrm{J\,m^{-3}}$ |
| $K_i$ | powierzchniowa stała anizotropii interfejsowej (iPMA) | $\mathrm{J\,m^{-2}}$ |
| $\mathbf u$ | lokalny jednostkowy wektor osi anizotropii jednoosiowej | $1$ |
| $\hat{\mathbf n}$ | lokalny jednostkowy wektor normalny powłoki / interfejsu DMI | $1$ |
| $\hat{\mathbf n}_\Gamma$ | lokalna zewnętrzna normalna geometryczna powierzchni $\Gamma_{\mathrm{int}}$ | $1$ |
| $\boldsymbol\nu$ | zewnętrzna jednostkowa normalna do brzegu $\partial\Omega_m$ | $1$ |
| $D$ | współczynnik interfejsowego DMI ($C_{nv}$) | $\mathrm{J\,m^{-2}}$ |
| $\mathbf d$ | lokalny wektor interfejsowego DMI $D(\mathbf r)\hat{\mathbf n}(\mathbf r)$ | $\mathrm{J\,m^{-2}}$ |
| $w_{\mathrm i}$ | kanoniczna gęstość energii Lifshitza interfejsowego DMI (Forma A) | $\mathrm{J\,m^{-3}}$ |
| $w_{\mathrm i}^{(B)}$ | niepoprawna przy $\nabla\hat{\mathbf n}\neq\mathbf 0$ gęstość z pochodną wewnątrz $(\mathbf m\cdot\hat{\mathbf n})$ | $\mathrm{J\,m^{-3}}$ |
| $E_{\mathrm{ex}}$ | całkowita energia wymiany | $\mathrm{J}$ |
| $E_{\mathrm{uni}}$ | całkowita energia objętościowej anizotropii jednoosiowej | $\mathrm{J}$ |
| $E_{\mathrm{iPMA}}$ | całkowita energia powierzchniowej anizotropii interfejsowej | $\mathrm{J}$ |
| $E_{\mathrm i}$ | całkowita energia interfejsowego DMI | $\mathrm{J}$ |
| $\mathbf H_{\mathrm{uni}}$ | pole efektywne anizotropii jednoosiowej | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{\mathrm i}$ | pole efektywne krzywoliniowego interfejsowego DMI | $\mathrm{A\,m^{-1}}$ |
| $I$ | trójwymiarowy tensor jednostkowy | $1$ |
| $R$ | promień krzywizny powierzchni środkowej cylindra lub sfery | $\mathrm{m}$ |
| $\rho$ | promień lokalny w układzie cylindrycznym | $\mathrm{m}$ |
| $\varphi$ | kąt azymutalny w układzie cylindrycznym | $\mathrm{rad}$ |
| $z$ | współrzędna osiowa w układzie cylindrycznym | $\mathrm{m}$ |
| $\hat{\mathbf e}_r$ | jednostkowy wektor radialny w układzie sferycznym | $1$ |
| $\hat{\mathbf e}_\rho, \hat{\mathbf e}_\varphi, \hat{\mathbf e}_z$ | ortonormalne wersory bazy cylindrycznej Darboux | $1$ |
| $h$ | grubość powłoki w kierunku normalnym | $\mathrm{m}$ |
| $V_{\mathrm{shell}}$ | objętość powłoki sferycznej | $\mathrm{m^3}$ |
| $H_{0,z}$ | osiowe zewnętrzne pole magnetyczne na nanorurce | $\mathrm{A\,m^{-1}}$ |
| $k_z$ | osiowa składowa wektora falowego fali spinowej | $\mathrm{rad\,m^{-1}}$ |
| $m_{\mathrm{az}}$ | azymutalna liczba falowa modu na nanorurce | $1$ |
| $\omega$ | częstość kołowa modu fali spinowej | $\mathrm{rad\,s^{-1}}$ |
| $\Delta\omega$ | asymetria (niewzajemność) częstości kołowej $\omega(-m_{\mathrm{az}})-\omega(+m_{\mathrm{az}})$ | $\mathrm{rad\,s^{-1}}$ |
| $h_\rho, h_\varphi$ | diagonalne sztywności Hesjanu w bazie $(\hat{\mathbf e}_\rho,\hat{\mathbf e}_\varphi)$ | $\mathrm{J\,m^{-3}}$ |
| $\Theta$ | lokalny kąt odchylenia $\mathbf m$ od normalnej $\hat{\mathbf e}_\rho$ na łuku | $\mathrm{rad}$ |
| $\Phi_0$ | półkąt rozpiętości otwartego łuku kołowego | $\mathrm{rad}$ |
| $\Delta x, \Delta y, \Delta z$ | rozmiary komórki siatki kartezjańskiej FDM | $\mathrm{m}$ |
| $\vartheta_i$ | ułamek wypełnienia objętości komórki FDM $i$ (cut-cell) | $1$ |
| $\vartheta_{\min}$ | dolny próg stabilności ułamka objętości komórki cut-cell ($0.05$) | $1$ |
| $f_{i\to j}$ | ułamek powierzchni (apertura) ścianki FDM między komórkami $i$ oraz $j$ | $1$ |
| $A_{\mathrm{face},b}$ | pole przekroju pełnej ścianki komórki FDM prostopadłej do osi $b$ | $\mathrm{m^2}$ |
| $\hat{\mathbf e}_{i\to j}$ | skierowany wektor jednostkowy osi kartezjańskiej od komórki $i$ do $j$ | $1$ |
| $\mathcal N_{\mathrm{act}}(i)$ | zbiór aktywnych sąsiadów kartezjańskich komórki FDM $i$ | $1$ |
| $\mathbf d_i$ | wektor interfejsowego DMI $D_i\hat{\mathbf n}_i$ w aktywnej komórce FDM $i$ | $\mathrm{J\,m^{-2}}$ |
| $\mathbf d_{ij}$ | średnia arytmetyczna wektora DMI na ściance $\frac{1}{2}(\mathbf d_i+\mathbf d_j)$ | $\mathrm{J\,m^{-2}}$ |
| $\mathbf D_{i\to j}$ | dyskretny wektor Moriyi na więzi FDM $i\to j$ | $\mathrm{J}$ |
| $V_i$ | efektywna objętość komórki FDM $\vartheta_i\Delta x\Delta y\Delta z$ | $\mathrm{m^3}$ |
| $E_{\mathrm i}^{\mathrm{FDM}}$ | dyskretna energia całkowita krzywoliniowego iDMI w FDM | $\mathrm{J}$ |
| $\mathbf H_{\mathrm i, i}^{\mathrm{FDM}}$ | dyskretne pole efektywne krzywoliniowego iDMI w komórce FDM $i$ | $\mathrm{A\,m^{-1}}$ |
| $\mathcal E_m$ | zbiór elementów objętościowych domeny magnetycznej w siatce FEM | $1$ |
| $Q_e$ | reguła i zbiór punktów kwadratury na elemencie FEM $e$ | $1$ |
| $N$ | liczba aktywnych węzłów magnetycznych P1 w siatce FEM | $1$ |
| $\mathcal N(i)$ | zbiór węzłów sąsiednich połączonych krawędzią CSR z węzłem FEM $i$ | $1$ |
| $\mathbf m_h$ | dyskretne węzłowe pole magnetyzacji P1 w FEM | $1$ |
| $\mathbf m_i, \mathbf m_j$ | wektory magnetyzacji w komórkach lub węzłach dyskretnych $i, j$ | $1$ |
| $\tilde{\phi}_{e,i}$ | zorientowana funkcja bazowa P1 węzła $i$ na elemencie FEM $e$ | $1$ |
| $w_q$ | waga punktu kwadratury $q \in Q_e$ na elemencie odniesienia | $1$ |
| $J_e$ | wyznacznik jakobianu odwzorowania geometrycznego elementu FEM $e$ | $\mathrm{m^3}$ |
| $\mathbf d_e$ | interpolowany P1 wektor DMI $\sum_a \tilde{\phi}_{e,a}(q)\mathbf d_a$ ($\mathbf d_a = D_a\hat{\mathbf n}_a$) na elemencie $e$ | $\mathrm{J\,m^{-2}}$ |
| $\mathbf d_{ij}^{\mathrm{int}}$ | antysymetryczny wektor krawędziowy CSR krzywoliniowego iDMI w FEM | $\mathrm{J}$ |
| $\mathbf R_i$ | węzłowy lub komórkowy gradient energii $\partial E/\partial\mathbf m_i$ | $\mathrm{J}$ |
| $M_{s,i}$ | lokalne namagnesowanie nasycenia w komórce lub węźle $i$ | $\mathrm{A\,m^{-1}}$ |
| $M_i^{\mathrm{lump}}$ | skupiona objętość masowa (lumped mass) węzła FEM $i$ | $\mathrm{m^3}$ |
| $\mathbf H_i^{\mathrm{DMI}}$ | węzłowe pole efektywne DMI w FEM po projekcji lumped-mass | $\mathrm{A\,m^{-1}}$ |

(assumptions-and-validity)=
## 4. Założenia i zakres ważności

1. **Kontinuum mikromagnetyczne.** Promień krzywizny powierzchni środkowej
   $R_{\min} = \min(\kappa_1^{-1}, \kappa_2^{-1})$ oraz długość wymiany
   $\ell_{\mathrm{ex}} = \sqrt{2A/(\mu_0 M_s^2)}$ są znacznie większe od stałej
   sieci krystalicznej $a_0$ ($R_{\min} \gg a_0$); dla osobliwości o skali
   atomowej wymagany jest model atomistyczny.
2. **Rozdzielczość geometryczna siatki.** Zarówno rozmiar komórki FDM
   $\Delta x$, jak i maksymalna długość krawędzi elementu FEM $h_e$ muszą
   rozdzielać jednocześnie $\ell_{\mathrm{ex}}$, długość cykloidy DMI
   $\ell_{\mathrm{DMI}} = 4\pi A/|D|$ oraz lokalny promień krzywizny $R(\mathbf r)$
   (w Gmsh/OCC kontrolowane przez `curvature_factor` $\kappa = h_e / R \le 0.15$
   zgodnie z `0105-fem-meshing-production-acceptance.md`).
3. **Regularność i brak osobliwości pola normalnych $\hat{\mathbf n}(\mathbf r)$.**
   Pole $\hat{\mathbf n}(\mathbf r)$ musi mieć dobrze określoną normę dodatnią
   w każdym aktywnym punkcie kwadratury/węźle/komórce magnetyka. Próba użycia
   automatycznego pola `surface_normal` na pełnej kuli lub pełnym walcu
   zawierającym oś/centrum osobliwości ($\mathrm{SDF}$ ma tam nieciągły gradient
   $\|\nabla\Phi\| \to 0$, w przeciwieństwie do wydrążonej powłoki lub rurki)
   musi kończyć planowanie jawnym błędem walidacji `degenerate_normal_field` bez
   cichego podstawiania $(0,0,1)$.
4. **Wymagana dodatnia wymiana dla otwartego brzegu z DMI.** Dla każdego punktu
   z $\mathbf d(\mathbf r) \neq \mathbf 0$ w pobliżu otwartego brzegu
   $\partial\Omega_m$ lokalna sztywność wymiany $A(\mathbf r)$ musi być ściśle
   dodatnia, aby naturalny warunek {eq}`eq-curv-idmi-natural-bc` był dobrze
   postawiony. Przypadek $D = 0$ jest poprawnym operatorem zerowym (no-op) z
   zachowaniem wpisu w provenance.
5. **Geometria `SinWaveguide` i `ArchWaveguide`.** Istniejące prymitywy z noty
   `0161-shared-curved-waveguide-geometries.md` definiują przekrój pionowy w osi
   $z$ ($z \in [z_c(x)-H/2, z_c(x)+H/2)$), którego rzeczywista grubość normalna
   do linii środkowej wynosi $h_\perp(x) = H / \sqrt{1 + (z_c'(x))^2}$. Dla
   nachyleń $|z_c'(x)| \gtrsim 0.1$ dokładne modelowanie powłok o stałej
   grubości normalnej wymaga geometrii offsetowej wzdłuż normalnej lub importu
   CAD/STEP, natomiast lokalna normalna powierzchni środkowej wynosi
   $\hat{\mathbf n}(x) = (-z_c'(x), 0, 1)^\mathsf T / \sqrt{1 + (z_c'(x))^2}$.

(python-api)=
## 5. Publiczne API Python (stan bieżący oraz docelowy kontrakt DSL)

### 5.1 Stan bieżący a docelowe rozszerzenie autorskie

Audyt kodu (`packages/fullmag-py`, `crates/fullmag-ir`, `crates/fullmag-plan`)
wykazał asymetrię między warstwą wykonawczą a warstwą autorską:

- **Anizotropia jednoosiowa (`anisotropy_axis`):** wszystkie 4 ścieżki natywne
  (`FDM CPU`, `FDM GPU` FP64, `FEM CPU`, `FEM GPU` FP64) **posiadają już pełną
  obsługę przestrzennie zmiennego pola osi $\mathbf u_i \in S^2$** na komórkę lub
  węzeł P1 (`FdmMaterialIR.anisotropy_axis_field`, `FemPlanIR.anisotropy_axis_field`).
  Obecnie w Python DSL pole to można zasilić przez `fm.fields.sampled(..., component_count=3)`,
  stałe nadpisania regionalne z płynnym przejściem lub ziarna `fm.fields.voronoi(...)`.
  Brakuje natomiast niezależnego od siatki konstruktora geometrycznego
  `fm.fields.surface_normal(...)` oraz trójkomponentowego `fm.fields.vector_function(...)`.
- **Interfejsowe DMI (`fm.InterfacialDMI`):** konstruktor przyjmuje obecnie tylko
  skalar `D: float` oraz opcjonalny **pojedynczy stały wektor**
  `interface_normal: Sequence[float] | None = None` (wspierany w FEM CPU/GPU dla
  dowolnego stałego kierunku $\hat{\mathbf n} \in S^2$, natomiast w FDM CPU/GPU
  odrzucany dla każdego wektora różnego od $+\hat{\mathbf z}$).

Docelowy, wstecznie kompatybilny kontrakt publicznego DSL rozszerza `fm.fields` o
dwa deskryptory wektorowe (`surface_normal` oraz `vector_function`) akceptowane
zarówno przez `magnet.set_material_field("anisotropy_axis", ...)`, jak i przez
`fm.InterfacialDMI.interface_normal` oraz `MagnetHandle.dmi_interface_normal`:

| Python | Typ | Domyślna | Jednostka SI | Walidacja | Znaczenie | Wsparcie backendów | `ProblemIR` |
|---|---|---|---|---|---|---|---|
| `fm.InterfacialDMI.D` | `float` | `required` | $\mathrm{J\,m^{-2}}$ | skończony skalar rzeczywisty; oba znaki i zero dozwolone | stała siły i chiralności interfejsowego DMI | `FEM/FDM CPU/GPU` | `energy_terms[].D` |
| `fm.InterfacialDMI.interface_normal` | `Sequence[float] lub MaterialParameterField lub None` | `None` | $1$ | None oznacza (0,0,1); 3-krotka wymaga skończonych składowych i normy $>0$; pole wektorowe wymaga component_count == 3 i nieosobliwej normy $>10^{-8}$ w każdym punkcie aktywnym | jednostkowa normalna symetrii $C_{nv}$ (stała lub krzywoliniowa) | FDM CPU/GPU FP64 i FEM CPU/GPU FP64 implemented (FP32 krzywoliniowe/nie-+z na FDM GPU odrzucane fail-closed) | `energy_terms[].interface_normal / interface_normal_field` |
| `fm.fields.sampled` | `SampledParameterField` | `required` | $1$ | niepusty asset_id, component_count == 3 dla osi/normalnej, location równe "cell" (FDM) lub "node" (FEM), skończone trójki o normie $>10^{-12}$ | jawnie spróbkowane na siatce pole wektorowe osi anizotropii lub normalnej | anisotropy_axis i dmi_interface_normal: FDM CPU, FDM GPU (FP64), FEM CPU, FEM GPU (FP64) implemented | `material_field_assets[]` |
| `fm.fields.surface_normal` | `SurfaceNormalParameterField` | `polarity="outward"` | $1$ | polarity w {"outward", "inward"}, source w {"auto", "analytic_sdf", "cad_brep", "mesh_harmonic"}, odrzucenie osi/centrum osobliwości | automatyczne geometryczne pole jednostkowej normalnej zakrzywionej powłoki | FDM CPU, FDM GPU (FP64), FEM CPU, FEM GPU (FP64) implemented | `material_parameter_fields[].value / energy_terms[].interface_normal_field` |
| `fm.fields.vector_function` | `VectorFunctionParameterField` | `frame="object"` | $1$ | 3-krotka wyrażeń field_expr.v1 (x, y, z), frame w {"object", "world"}, nieosobliwa norma $>10^{-8}$ w każdym punkcie aktywnym | analityczne trójkomponentowe pole wektorowe osi anizotropii lub normalnej interfejsu | FDM CPU, FDM GPU (FP64), FEM CPU, FEM GPU (FP64) implemented | `material_parameter_fields[].value / energy_terms[].interface_normal_field` |

### 5.2 Wykonywalny przykład stage-first (bieżący kontrakt `Sampled` dla radialnego PMA na powłoce sferycznej)

Poniższy kompletny scenariusz używa wyłącznie publicznego, stage-first API
`fm.study(...)` (wzorzec `tests/standard_problems/mumag/sp4/fem/scenarios/relax_projected_gradient_bb.py`)
i przechodzi już dziś pełny lowering `study.to_ir()` dla powłoki sferycznej z
przestrzennie zmiennym polem osi anizotropii `anisotropy_axis`. Kontrakt fazy
planowania (`plan_fem` / `study.run()`): długość listy `values` w zasobie
`Sampled` musi odpowiadać liczbie wygenerowanych węzłów siatki FEM
(`len(values) == 3 * n_nodes`; w przeciwnym razie planner zwraca typowany błąd
`sampled_material_field_length_mismatch`), natomiast stały wektor
`interface_normal=(0.0, 0.0, 1.0)` ilustruje obecne ograniczenie rewizji
`49b89a53b` przed wdrożeniem deskryptora `fm.fields.surface_normal(...)`:

```python
# %% configure strict FP64 FEM study
import fullmag as fm

study = fm.study("spherical_shell_curvilinear_pma_fem")
study.engine("fem")
study.device("cpu", precision="double")
study.mode("strict")
study.wait_for_solve(True)

study.universe(
    mode="manual",
    size=(160e-9, 160e-9, 160e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
study.universe.mesh(
    minimum_element_size=4e-9,
    maximum_element_size=30e-9,
    maximum_element_growth_rate=1.7,
    grading="geometric",
)

# %% define hollow spherical shell CSG geometry and base material parameters
outer = fm.Sphere(radius=31e-9, name="outer_sphere")
inner = fm.Sphere(radius=29e-9, name="inner_sphere")
shell = study.geometry(
    fm.Difference(outer, inner, name="spherical_shell"),
    name="spherical_shell",
)
shell.Ms = 8.0e5
shell.Aex = 1.3e-11
shell.alpha = 0.05
shell.Ku1 = 4.5e5
shell.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))

# %% attach sampled 3-vector surface-normal anisotropy axis asset and relaxation stage
radial_axis_asset = fm.fields.sampled(
    asset_id="shell_radial_normals_v1",
    component_count=3,
    location="node",
    unit="1",
    values=[
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
        0.0, 0.0, 1.0,
    ],
)
shell.set_material_field("anisotropy_axis", radial_axis_asset)
study.terms.add(fm.InterfacialDMI(D=1.5e-3, interface_normal=(0.0, 0.0, 1.0)))
study.demag(realization="poisson_robin")

study.stages.add_relax(
    stage_id="relax_shell",
    algorithm="projected_gradient_bb",
    max_steps=50_000,
    tolT=1.0e-7,
)
```

(problem-ir)=
## 6. Kanoniczny `ProblemIR` i mapowanie Python → IR

### 6.1 Bieżąca oraz rozszerzona reprezentacja w `ProblemIR`

Dla istniejącego stałego wektora normalnego `fm.InterfacialDMI(D=1.5e-3, interface_normal=(0.0, 0.0, 1.0))`
kanoniczna serializacja `to_ir()` ma postać:

```json
{
  "kind": "interfacial_dmi",
  "D": 0.0015,
  "interface_normal": [0.0, 0.0, 1.0]
}
```

Docelowe rozszerzenie krzywoliniowe w `crates/fullmag-ir` zachowuje pełną
kompatybilność wsteczną dla tablicy `[f64; 3]`, dodając wariant deskryptora pola
wektorowego `VectorFieldSpecIR` współdzielony przez `MaterialParameterFieldIR`
(dla `anisotropy_axis` i osi kubicznych) oraz `EnergyTermIR::InterfacialDmi`:

```json
{
  "kind": "interfacial_dmi",
  "D": 0.0015,
  "interface_normal_field": {
    "kind": "surface_normal",
    "polarity": "outward",
    "source": "auto"
  }
}
```

Mapowanie warstw `Python DSL -> ProblemIR -> PlanIR`:

| Konstrukt Python | Pole w `ProblemIR` | Rozwiązany bufor w `FdmPlanIR` / `FemPlanIR` |
|---|---|---|
| `fm.InterfacialDMI.D` | `energy_terms[].D` (lub materiałowe `materials[].dind` / `dind_field`) | `FdmPlanIR`: per-cell `dmi_vector_field: Option<Vec<[f64; 3]>>`; `FemPlanIR`: węzłowe/kwadraturowe `dind_field` + `dmi_normal_field` składane do CSR $\mathbf d_{ij}^{\mathrm{int}}$ |
| `fm.InterfacialDMI.interface_normal` | `energy_terms[].interface_normal` (stałe `[f64; 3]`) lub `interface_normal_field` (`VectorFieldSpecIR`) | normalizacja $\hat{\mathbf n}(\mathbf r) = \mathbf n/\|\mathbf n\|$ w każdym punkcie aktywnym podczas planowania |
| `fm.fields.sampled` | `material_field_assets[]` + `material_parameter_fields[].value` | `FdmMaterialIR.anisotropy_axis_field` (`location="cell"`) lub `FemPlanIR.anisotropy_axis_field` (`location="node"`) |
| `fm.fields.surface_normal` | `material_parameter_fields[].value` (`kind="surface_normal"`, lub `object_regions[].material_overrides[].value`) | ewaluacja 4-poziomowego potoku normalnych w `crates/fullmag-plan` do znormalizowanych wektorów komórkowych/węzłowych |

(round-trip-and-failure-semantics)=
## 7. Round-trip, capability, provenance i semantyka błędów

Architektura Fullmaga rozdziela ściśle cztery pojęcia kontraktowe:

- **`requested intent`**: jawnie zadeklarowana przez użytkownika dyskretyzacja
  (`fdm`, `fem`, `auto`), urządzenie (`cpu`, `gpu`, `auto`), precyzja (`double`,
  `single`), tryb wykonania (`strict`, `extended`) oraz źródło pola normalnych
  (`"auto"`, `"analytic_sdf"`, `"cad_brep"`, `"mesh_harmonic"` lub `"sampled"`),
  zapisywane bez utraty w `ProblemIR` i eksporcie skryptu z UI.
- **`resolved execution`**: wybrany przez planner konkretny wariant operatora
  (np. `fdm_bond_moriya_staircase_fp64`, `fdm_bond_moriya_cutcell_t0_fp64`,
  `fem_p1_csr_quadrature_curvilinear_fp64`) oraz faktycznie użyta metoda
  wyznaczenia normalnych (np. `analytic_sdf` dla powłoki CSG vs `mesh_harmonic`
  dla zaimportowanego pliku `.stl`), utrwalane w manifeście i receipt.
- **`validation errors`**: typowane odrzucenia na etapie walidacji IR i
  planowania przed alokacją zasobów GPU/CPU:
  1. `degenerate_normal_field` — gdy $\|\mathbf n(\mathbf r)\| \le 10^{-8}$ w
     aktywnej komórce, węźle lub punkcie kwadratury (np. użycie `surface_normal`
     na pełnej kuli zawierającej środek $r = 0$);
  2. `fdm_dmi_missing_exchange_on_open_boundary` — gdy $D(\mathbf r) \neq 0$ na
     komórce brzegowej z $A(\mathbf r) \le 0$;
  3. `sampled_material_field_length_mismatch` / `sampled_material_field_owner_mismatch` — gdy
     bufor `Sampled` nie zgadza się 1:1 z liczbą komórek FDM lub węzłów FEM albo z lokalizacją nośnika;
  4. `mixed_dmi_channels_forbidden` — przy próbie łączenia `RotatedInterfacialDMI`
     z krzywoliniowym `InterfacialDMI`.
- **`unsupported combinations`**: jawne blokady fail-closed bez cichego
  fallbacku:
  1. wymuszone `precision="single"` (`FP32`) na `FDM GPU` z przestrzennie
     zmiennymi polami materiałowymi (`anisotropy_axis_field`, `ku1_field`,
     krzywoliniowe $\mathbf d_i$) jest odrzucane błędem
     `spatial_material_requires_fp64`;
  2. wymuszone `device="gpu"` przy braku skompilowanego bufora/kernela kończy się
     błędem bez cichego przełączenia na CPU;
  3. skalarne `fm.fields.function` / `Linear` / `Radial` przypisane do parametru
     wektorowego (`anisotropy_axis`, `dmi_interface_normal`) oraz wektorowe
     `surface_normal` / `vector_function` przypisane do parametru skalarnego są
     odrzucane fail-closed w walidatorze `ProblemIR` i `fullmag-authoring`.

(discrete-realization)=
## 8. Realizacje dyskretne w czterech ścieżkach wykonawczych

### 8.1 Uniwersalny zachowawczy operator FDM: Bond-Moriya (`FDM CPU` i `FDM GPU`)

Niech aktywne komórki siatki kartezjańskiej $\Delta x \times \Delta y \times \Delta z$
posiadają ułamki wypełnienia objętości $\vartheta_i \in [\vartheta_{\min}, 1]$
($\vartheta_{\min} = 0.05$, $V_i = \vartheta_i\Delta x\Delta y\Delta z$; dla
standardowej siatki binarnej $\vartheta_i \equiv 1$) oraz apertury ścianek
$f_{i\to j} \in [0, 1]$ na więziach między aktywnymi sąsiadami $i$ oraz
$j = i \pm \hat{\mathbf e}_b$ ($b\in\{x,y,z\}$, pole przekroju ścianki
$A_{\mathrm{face},b} = \Delta x\Delta y\Delta z / \Delta x_b$). Obowiązuje
twardy niezmiennik maskowania próżni: jeżeli którakolwiek z komórek $i, j$ jest
nieaktywna ($\vartheta \le \vartheta_{\min}$, $\mathbf m = \mathbf 0$), to
$f_{i\to j} \equiv 0$ zarówno w operatorze wymiany T0, jak i w operatorze DMI
(zapobiega to niefizycznemu sprzężeniu spinu brzegowego z wektorem zerowym w
sąsiedniej pustej komórce, gdy zakrzywiony brzeg przecina ściankę na głębokość
mniejszą niż podsiatka kwadratury objętościowej). W każdej aktywnej komórce
przechowujemy wektor $\mathbf d_i = D_i\hat{\mathbf n}_i \in \mathbb R^3$.

Na każdej aktywnej ściance wewnętrznej definiujemy **średnią arytmetyczną**
$\mathbf d_{ij} = \frac{1}{2}(\mathbf d_i + \mathbf d_j)$ oraz antysymetryczny
dyskretny wektor Moriyi:

```{math}
:label: eq-curv-fdm-bond-moriya-vector
\mathbf D_{i\to j}
= f_{i\to j}\,A_{\mathrm{face},b}\,
\bigl(\hat{\mathbf e}_{i\to j} \times \mathbf d_{ij}\bigr)
= -\mathbf D_{j\to i},
\qquad
\mathbf d_{ij} = \frac{1}{2}\bigl(\mathbf d_i + \mathbf d_j\bigr).
```

> **Dlaczego średnia arytmetyczna, a nie harmoniczna?**
> Na zakrzywionej powłoce kartezjańskie składowe $d_{x,i}, d_{y,i}, d_{z,i}$ są
> gładkimi rzutami geometrycznymi, które wielokrotnie przechodzą przez zero i
> zmieniają znak między sąsiednimi komórkami ($a b < 0$, $a + b \approx 0$).
> Średnia harmoniczna $2ab/(a+b)$ stosowana w `mumax+` i `magnum.np` ma tam
> niefizyczny biegun $\pm\infty$ (w teście `TestExternalSolverCurvilinearPitfalls`
> wzmocnienie błędu przekracza $10^4\,|D|$). Średnia arytmetyczna $\frac{1}{2}(\mathbf d_i+\mathbf d_j)$
> jest gładka, ograniczona przez $\max_i\|\mathbf d_i\|$, dokładna drugiego rzędu
> $O(\Delta x_b^2)$ oraz ściśle symetryczna ($\mathbf d_{ij} = \mathbf d_{ji}$).
> Na ostrym styku magnetyk–próżnia więź nie jest aktywna ($f_{i\to j} = 0$),
> więc średnia arytmetyczna nie rozmywa ostrej granicy domeny.

Dyskretna energia całkowita, gradient komórkowy $\mathbf R_i = \partial E_{\mathrm i}^{\mathrm{FDM}}/\partial\mathbf m_i$
oraz pole efektywne w `FDM CPU` i `FDM GPU` wynoszą

```{math}
:label: eq-curv-fdm-energy-field
E_{\mathrm i}^{\mathrm{FDM}}(\mathbf m)
= \frac{1}{2}\sum_{i}\sum_{j\in\mathcal N_{\mathrm{act}}(i)}
\mathbf D_{i\to j}\cdot(\mathbf m_j \times \mathbf m_i),
\qquad
\mathbf R_i = \sum_{j\in\mathcal N_{\mathrm{act}}(i)} \mathbf D_{i\to j}\times\mathbf m_j,
\qquad
\mathbf H_{\mathrm i, i}^{\mathrm{FDM}}
= -\frac{\mathbf R_i}{\mu_0 M_{s,i} V_i}.
```

Operator {eq}`eq-curv-fdm-energy-field` posiada cztery kluczowe własności
udowodnione w `TestDiscreteFdmBondMoriyaAndFemCsr`:

1. **Ścisła zgodność wsteczna z istniejącym FDM Fullmaga.** Dla jednorodnego
   $\mathbf d_i = (0, 0, D)^\mathsf T$ oraz $\vartheta_i = f_{i\to j} = 1$ wzór
   {eq}`eq-curv-fdm-energy-field` redukuje się **tożsamościowo z dokładnością
   maszynową ($<10^{-14}$)** — w każdej komórce wewnętrznej, ściankowej,
   krawędziowej i narożnej — do obecnego centralnego szablonu FDM Fullmaga wraz
   z korektą brzegową Roharta–Thiaville’a `interfacial_dmi_boundary_correction`!
   Brak aktywnej więzi po stronie próżni automatycznie wytwarza dokładny człon
   brzegowy $\Delta\mathbf H_{\mathrm{bc}}$ bez jakichkolwiek instrukcji
   warunkowych dla komórek ducha i działa poprawnie nawet dla powłok o grubości
   jednego woksela (gdzie `BORIS` błędnie zeruje pochodne).
2. **Ścisła dyskretna samosprzężoność i obecność członu $\nabla\times\mathbf d$.**
   Ponieważ $\mathbf D_{j\to i} = -\mathbf D_{i\to j}$, macierz operatora spełnia
   $K = K^{\mathsf T}$ dla dowolnego pola $\mathbf d_i$, a jej rozwinięcie Taylora
   wewnątrz domeny odtwarza z rzędem $O(\Delta x^2)$ pełną silną postać
   {eq}`eq-curv-idmi-strong-field` łącznie z członem
   $(\mu_0 M_s)^{-1}\mathbf m\times(\nabla\times\mathbf d)$.
3. **Redukcja błędu schodkowego (Cut-Cell Tier T0+).** Połączenie wyzerowanych na
   styku z próżnią apertur ścianek $f_{i\to j}$ oraz objętości $\vartheta_i$
   wyznaczonych z funkcji SDF (`BoundaryGeometryIR`) w wymianie T0 i w równaniu
   {eq}`eq-curv-fdm-bond-moriya-vector` redukuje błąd RMS kąta równowagi na
   zakrzywionym łuku przeszło dwukrotnie względem siatki schodkowej przy tym
   samym kroku $\Delta x = 2\,\mathrm{nm}$ ($4.08\times 10^{-3}\,\mathrm{rad}$ vs
   $8.97\times 10^{-3}\,\mathrm{rad}$).
4. **Realizacja `FDM GPU` (CUDA FP64).** Bufory SoA `dmi_dx, dmi_dy, dmi_dz`
   (`double*`, długość $N_{\mathrm{cells}}$) rezydują stale w pamięci urządzenia.
   W zfuzowanym kernelu RK (`demag_fp64.cu` / `multilayer_dmi.cu`) każdy wątek
   komórki $i$ iteruje po 6 sąsiadach kartezjańskich bez atomików; podczas
   relaksacji PGBB redukcja energii i przyrostu energii używa arytmetyki
   kompensowanej (`double-double`), bez transferów pól na hosta w pętli gorącej.

### 8.2 Ujednolicony antysymetryczny operator CSR w FEM (`FEM CPU` i `FEM GPU`)

W ścieżkach `FEM CPU` (`backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp`)
oraz `FEM GPU` (`backends/fem/gpu/cuda/interactions/dmi/dmi_csr_operator.cpp` i
`dmi_csr_kernels.cu`, nota `1001`) magnetyzacja jest reprezentowana w przestrzeni
węzłowej P1: $\mathbf m_h(\mathbf x) = \sum_{i=0}^{N-1} \mathbf m_i \phi_i(\mathbf x)$.
Podstawienie $\mathbf m_h$ oraz funkcji testowej $\mathbf v_h$ bezpośrednio do
dokładnej pierwszej wariacji {eq}`eq-curv-idmi-first-variation` dla **dowolnie
zmiennego przestrzennie** pola $\mathbf d(\mathbf x) = D(\mathbf x)\hat{\mathbf n}(\mathbf x)$
pokazuje, że energia i residual zachowują dokładną postać kwadratową z
**antysymetrycznymi wektorami krawędziowymi CSR** $\mathbf d_{ij}^{\mathrm{int}} = -\mathbf d_{ji}^{\mathrm{int}}$,
o ile iloczyn wektorowy z $\mathbf d_e(q)$ zostanie przeniesiony **do wnętrza
pętli po punktach kwadratury** $q \in Q_e$ na każdym elemencie magnetycznym
$e \in \mathcal E_m$ (`tet4`, `prism6`, `pyramid5`, `hex8`):

```{math}
:label: eq-curv-fem-csr-edge-vector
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

Przy tak zmontowanej macierzy CSR `d_xyz[3 * nnz]` wyrażenia wykonawcze dla
residualu, pola efektywnego i energii pozostają **identyczne** z notą `1001`:

```{math}
:label: eq-curv-fem-csr-runtime
\mathbf R_i = \sum_{j\in\mathcal N(i)} \mathbf d_{ij}^{\mathrm{int}} \times \mathbf m_j,
\qquad
\mathbf H_i^{\mathrm{DMI}} = -\frac{\mathbf R_i}{\mu_0 M_{s,i} M_i^{\mathrm{lump}}},
\qquad
E_{\mathrm i}(\mathbf m_h) = \frac{1}{2}\sum_{i=0}^{N-1} \mathbf m_i\cdot\mathbf R_i.
```

Konsekwencje architektoniczne dla `FEM CPU` i `FEM GPU` są zasadnicze:

1. **Zerowy narzut w kroku czasowym i relaksacyjnym na CPU i GPU.** Ponieważ pole
   $\mathbf d_e(q) = \mathbf d_h(\mathbf x_q) = \sum_a \tilde{\phi}_{e,a}(q)\,\mathbf d_a$
   (gdzie przy aktywnym `dmi_normal_field` interpolowany jest pojedynczy węzłowy
   wektor P1 $\mathbf d_a = D_a\hat{\mathbf n}_a$, zachowujący stopień liniowy
   nawet przy równoczesnej zmienności $D_a$ i $\hat{\mathbf n}_a$, natomiast przy
   braku `dmi_normal_field` zachowana jest dotychczasowa średnia elementowa
   $D_e\hat{\mathbf n}$) jest nieruchome względem siatki, jest ono całkowane
   **jednorazowo podczas montażu macierzy CSR** w `build_gpu_dmi_csr_from_mfem`.
   Istniejące kernele CUDA `dmi_csr_field_energy_kernel`,
   `dmi_csr_energy_difference_kernel` (z dokładną różnicą spolaryzowaną
   `gpu_relax_dd` dla PGBB/NCG) oraz kernele periodyczne
   `dmi_csr_periodic_residual_energy_kernel` (przy spełnieniu warunku okresowości
   pola $\mathbf d(\mathbf x)$ na parach węzłów szwu PBC w redukcji
   $P^{\mathsf T} D P$) działają **bez żadnej modyfikacji kodu GPU** na
   wszystkich topologiach (`tet4`, `prism6`, `mixed_p1` oraz dla zmiennego
   $\mathbf d(\mathbf x)$ na płaskich warstwach `pure_prism_p2`). Na ścieżce
   `FEM CPU` skrót `compute_interfacial_dmi_csr_fingerprint` w
   `dmi_interfacial.cpp` musi dodatkowo haszować `dmi_normal_field`, a ścieżka
   rezerwowa `accumulate_element` interpolować $\mathbf d_e(q)$ w punktach
   kwadratury (legacy kernel `dmi_kernels.cu` odrzuca `dmi_normal_field`
   fail-closed).
2. **Reguła kwadratury na sympleksach i elementach wieloliniowych.** Na
   afinicznych czworościanach `tet4` ($p_e = 1$) wyrażenie podcałkowe
   $\tilde{\phi}_{e,i}(\nabla\tilde{\phi}_{e,j})\times\mathbf d_h(\mathbf x)$ ma
   stopień wielomianowy $1 + 0 + 1 = 2$, więc istniejąca reguła MFEM
   `IntRules.Get(TETRAHEDRON, 2 * fe->GetOrder())` (`order = 2`) całkuje równanie
   {eq}`eq-curv-fem-csr-edge-vector` **dokładnie**. Na elementach wieloliniowych
   (`prism6`, `pyramid5`, `hex8`) dla $p_e = 1$ iloczyn funkcji bazowych w
   składniku $\tilde{\phi}_{e,i}(\partial_\zeta\tilde{\phi}_{e,j})\times\mathbf d_h$
   osiąga stopień $3$ w płaszczyźnie podstawy $(\xi,\eta)$ (a na radialnie
   zbieżnych graniastosłupach powłoki dochodzi nieliniowość kofaktorów jakobianu),
   dlatego montaż krzywoliniowego CSR powinien używać na nich reguły podwyższonego
   rzędu `3 * fe->GetOrder()` (`order = 3` dla $p_e = 1$); niezależnie od wybranego
   rzędu kwadratury punktowa antysymetria podcałkowa gwarantuje ścisłą tożsamość
   $\mathbf d_{ji}^{\mathrm{int}} = -\mathbf d_{ij}^{\mathrm{int}}$.
3. **Automatyczny zakrzywiony warunek brzegowy bez błędu skalowania `TetraX`.**
   Ponieważ równanie {eq}`eq-curv-fem-csr-edge-vector` pochodzi bezpośrednio z
   niecałkowanej przez części pierwszej wariacji {eq}`eq-curv-idmi-first-variation`,
   nie wymaga osobnego montażu macierzy powierzchniowej na $\partial\Omega_m$,
   eliminując całkowicie błąd wymiarowy `normalize(nv_n)` obecny w `TetraX`
   (`sample_mesh.py:361`) i wymuszając warunek {eq}`eq-curv-idmi-natural-bc`
   ze zbieżnością $O(h^2)$ kąta magnetyzacji (w teście łuku kołowego błąd spada
   $3.75\times$ przy dwukrotnym zagęszczeniu siatki do $7.94\times 10^{-4}\,\mathrm{rad}$).

### 8.3 Czteropoziomowy potok wyznaczania pola normalnych $\hat{\mathbf n}(\mathbf r)$ w plannerze

Aby obsłużyć zarówno analityczne prymitywy CSG, dokładną geometrię CAD/STEP, jak i
niestrukturalne siatki powłokowe (np. `.stl` / buckyball), `crates/fullmag-plan`
rozwiązuje `SurfaceNormalParameterField` według deterministycznej hierarchii:

1. **Poziom 1 — Analityczny gradient SDF / powierzchni środkowej (`analytic_sdf`):**
   dla prymitywów zakrzywionych (`Sphere`, `Ellipsoid`, `Cylinder`, wydrążona
   rurka `Difference(Cylinder, Cylinder)`, wydrążona sfera `Difference(Sphere, Sphere)`,
   `Cone`, `Torus`, `SinWaveguide`, `ArchWaveguide` z transformacjami sztywnymi
   `Translate` / `Transform`) normalna wynika analitycznie z $\pm\nabla\Phi(\mathbf x)/\|\nabla\Phi(\mathbf x)\|$.
2. **Poziom 2 — Rzutowanie na dokładną powierzchnię B-rep OpenCASCADE (`cad_brep`):**
   podczas generacji siatki FEM z CAD/STEP/OCC (`_gmsh_occ.py`) węzły powłoki są
   rzutowane na wskazaną ścianę B-rep z pobraniem dokładnej normalnej parametrycznej
   $(u, v)$.
3. **Poziom 3 — Ekstrakcja normalnych ścianek brzegowych i rozszerzenie harmoniczne
   na wnętrze powłoki (`mesh_harmonic`, dla siatek `.stl` / `.msh`):**
   - na zewnętrznej powierzchni powłoki $\Gamma_{\mathrm{int}} \subset \partial\Omega_m$
     wektory normalne ścianek $\mathbf N_f = S_f \hat{\boldsymbol\nu}_f$ (ważone
     polem trójkąta $S_f$, wzorem `build_demag_boundary_surface`) są akumulowane
     do węzłów brzegowych $\mathbf N_i = \sum_{f\ni i} S_f \hat{\boldsymbol\nu}_f$
     i normalizowane do $\hat{\mathbf n}_i = \mathbf N_i / \|\mathbf N_i\|$;
   - dla węzłów wewnętrznych wielowarstwowej powłoki 3D rozwiązywane jest
     jednokrotnie ekranowane równanie Laplace’a $(M + \ell_n^2 K)\mathbf N = \mathbf 0$
     z warunkiem Dirichleta $\mathbf N|_{\Gamma_{\mathrm{int}}} = \hat{\mathbf n}_{\Gamma}$,
     a następnie $\hat{\mathbf n}_i = \mathbf N_i / \|\mathbf N_i\|$ z bramką
     fail-closed $\|\mathbf N_i\| > 10^{-8}$.
4. **Poziom 4 — Jawny zasób użytkownika (`sampled` lub `vector_function`):**
   bezpośrednia ewaluacja wzoru $(f_x, f_y, f_z)$ lub odczyt zwalidowanego zasobu
   `Sampled` z normalizacją punktową.

### 8.4 Macierz wsparcia i kwalifikacji czterech ścieżek

| Solver | Device | Przestrzennie zmienna oś PMA `anisotropy_axis` | Krzywoliniowe iDMI $\mathbf d(\mathbf r)=D(\mathbf r)\hat{\mathbf n}(\mathbf r)$ | Zakrzywione warunki brzegowe i geometria |
|---|---|---|---|---|
| `FDM` | `CPU` | `implemented` (`surface_normal`, `vector_function`, `Sampled`, regiony, `Voronoi`) | `implemented`: zachowawczy operator Bond-Moriya {eq}`eq-curv-fdm-energy-field` dla dowolnego $\mathbf d_i = D_i\hat{\mathbf n}_i$ (z zachowaniem bitowej zgodności dla $+\hat{\mathbf z}$) | `implemented`: cut-cell T0+ (`0550` + SDF $\vartheta_i$, symetryczne maskowane na próżni $f_{i\to j}$) dla `Cylinder`, `Sphere`, `Ellipsoid`, `Cone`, `Torus`, falowodów i CSG |
| `FDM` | `GPU` | `implemented` w **FP64** (SoA `anis_u{x,y,z}`; `surface_normal`/`vector_function`/`Sampled`; FP32 odrzucane fail-closed) | `implemented` w **FP64**: kernel CUDA Bond-Moriya (`dmi_bond_moriya.cuh`, SoA `dmi_d{x,y,z}`); zweryfikowany na RTX 4080 SUPER z `compute-sanitizer` (`0 errors`); FP32 fail-closed (`spatial_material_requires_fp64`) | `implemented` w **FP64**: T0+ cut-cell wymiana i Bond-Moriya iDMI z twardą izolacją próżni na ściankach |
| `FEM` | `CPU` | `implemented` (`surface_normal`, `vector_function`, `Sampled` węzłowy P1, regiony, `Voronoi`) | `implemented`: kwadraturowy montaż CSR {eq}`eq-curv-fem-csr-edge-vector` (`order=2` na `tet4`, `order=3` na `prism6`/`pyramid5`/`hex8`) z `dmi_normal_field`; zweryfikowany na sferze 964-węzłowej `prism6` | konforemne zakrzywione siatki 3D `tet4`/`prism6`/`mixed_p1` z naturalnym warunkiem {eq}`eq-curv-idmi-natural-bc` |
| `FEM` | `GPU` | `implemented` w **FP64** (`anisotropy_kernels.cu`; `surface_normal`/`vector_function`/`Sampled`) | `implemented` w **FP64**: identyczny kwadraturowy CSR na urządzeniu (0 zmian w kernelach SpMV GPU); zweryfikowany parytet CPU↔GPU (`< 1e-12`) na RTX 4080 SUPER z `compute-sanitizer` (`0 errors`) | identyczny operator CSR na urządzeniu i w relaksacji PGBB/NCG; Control Room UI obsługuje tryby `Uniform`/`Surface normal`/`Vector fn`/`Sampled` |

(implementation-mapping)=
## 9. Granice modułów, właściciele i provenance

Zgodnie z `docs/architecture/backend-golden-masterplan.md` nowa fizyka nie trafia
do `Context` ani `mfem_bridge.cpp`:

- **Python DSL i eksport skryptu:** `packages/fullmag-py/src/fullmag/fields.py`,
  `packages/fullmag-py/src/fullmag/model/energy.py` (`class InterfacialDMI`) oraz
  `packages/fullmag-py/src/fullmag/model/structure.py` (`class Material`).
- **Kanoniczny `ProblemIR` i walidacja:** `crates/fullmag-ir/src/study.rs`
  (`EnergyTermIR`), `crates/fullmag-ir/src/model.rs` (`MaterialIR`),
  `crates/fullmag-ir/src/plan.rs` (`FdmMaterialIR`, `FemPlanIR`, `BoundaryGeometryIR`).
- **Planner i potok normalnych:** `crates/fullmag-plan/src/material.rs`
  (`resolve_spatial_vector_parameter_for_owners`), `crates/fullmag-plan/src/fdm.rs`
  (`fdm_supports_interfacial_dmi_normal`), `crates/fullmag-plan/src/fem.rs`
  (`resolve_interfacial_dmi_normal`), `crates/fullmag-plan/src/boundary_geometry.rs`
  (`compute_boundary_geometry`).
- **Ścieżki natywne FDM:** `crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs`
  (`interfacial_dmi_field`), `crates/fullmag-engine/src/fdm/cpu/fields/anisotropy.rs`
  (`PreparedUniaxialAnisotropy`), `backends/fdm/gpu/cuda/interactions/demag_fp64.cu`,
  `backends/fdm/gpu/cuda/interactions/multilayer_anisotropy.cu` oraz
  `backends/fdm/gpu/cuda/interactions/exchange_t0_fp64.cu`.
- **Ścieżki natywne FEM:** `backends/fem/gpu/cuda/interactions/dmi/dmi_csr_operator.cpp`
  (`build_gpu_dmi_csr_from_mfem` — wspólny montaż CSR dla P1 CPU i GPU!),
  `backends/fem/src/dmi_weak_residual.cpp` (`dmi_accumulate_interfacial_residual`),
  `backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp`
  (`compute_interfacial_dmi_field`), `backends/fem/gpu/cuda/interactions/dmi/dmi_csr_kernels.cu`
  (`dmi_csr_field_energy_kernel`), `backends/fem/cpu/mfem/interactions/anisotropy_uniaxial.cpp`
  (`compute_uniaxial_anisotropy_field`) oraz
  `backends/fem/gpu/cuda/interactions/anisotropy/anisotropy_kernels.cu`
  (`uniaxial_anisotropy_field_energy_blocks_kernel`).

Provenance w planie i receipt musi zapisywać: żądany deskryptor normalnej
(`requested_normal_mode`), rozwiązaną metodę geometrii (`resolved_normal_source`),
skrót SHA-256 bufora normalnych, wariant dyskretny operatora DMI oraz potwierdzenie
`fallback_count = 0`.

(validation)=
## 10. Strategia i wyniki walidacji analitycznej oraz numerycznej

Wszystkie równania z rozdziałów 2 i 8 zostały poddane wykonywalnej weryfikacji
symbolicznej (`SymPy`) oraz numerycznej (`NumPy`/`SciPy`) w zestawie testowym
`scripts/test_curvilinear_geometries_physics_analytics.py` (**14/14 testów
zaliczonych w 7 klasach**):

1. **Dowód symboliczny rachunku wariacyjnego (`TestCurvilinearVariationalCalculusSymPy`):**
   potwierdzono tożsamościowo równania {eq}`eq-curv-exchange-darboux-cylinder`,
   {eq}`eq-curv-form-b-spurious-anisotropy`, {eq}`eq-curv-idmi-ibp`,
   {eq}`eq-curv-idmi-strong-field` oraz {eq}`eq-curv-idmi-natural-bc`.
2. **Zgodność wsteczna, samosprzężoność FDM Bond-Moriya oraz rząd kwadratury FEM
   CSR (`TestDiscreteFdmBondMoriyaAndFemCsr`):**
   - dla $\mathbf d_i = D\hat{\mathbf z}$ na nieregularnej masce 3D z otworami,
     schodkami i narożami maksymalna różnica pola względem referencyjnego
     szablonu Fullmaga + korekty ducha Roharta–Thiaville’a wynosi $<10^{-14}$
     względnie, a różnica energii $<10^{-24}\,\mathrm J$;
   - dla zakrzywionego, skręconego pola $\mathbf d(\mathbf r)$ z
     $\nabla\times\mathbf d \neq \mathbf 0$ centralna różnica skończona energii
     zgadza się z $-\sum_i \mu_0 M_{s,i} V_i \mathbf H_i\cdot\mathbf v_i$ z
     dokładnością względną $<10^{-12}$, a symetria operatora spełnia
     $|\langle\mathbf w,\mathbf H(\mathbf u)\rangle - \langle\mathbf u,\mathbf H(\mathbf w)\rangle| < 10^{-14}$;
   - na graniastosłupie `prism6` potwierdzono wobec dokładnej całki symbolicznej
     `SymPy`, że reguła kwadratury rzędu 3 daje dokładność maszynową $<10^{-14}$
     (podczas gdy reguła rzędu 2 ma błąd $\sim 1$–$2\%$ na iloczynach sześciennych),
     a obie reguły zachowują ścisłą antysymetrię $\mathbf d_{ji}^{\mathrm{int}} = -\mathbf d_{ij}^{\mathrm{int}}$
     do $10^{-15}$.
3. **Powłoka sferyczna 3D `tet4` FEM CSR (`TestSphericalShellAnalyticalAnd3dFemCsr`,
   $R = 30\,\mathrm{nm}$, $h = 1.5\,\mathrm{nm}$, ikosfera z 3 podziałami $\to$
   3840 czworościanów):** zmontowany kwadraturowo operator CSR {eq}`eq-curv-fem-csr-edge-vector`
   odtwarza dokładne wartości analityczne {eq}`eq-curv-sphere-hedgehog-energies`
   ($E_{\mathrm{ex}} = 8\pi A h$, $E_{\mathrm{uni}} = -(K_{u1}+K_{u2})V_{\mathrm{shell}}$,
   $E_{\mathrm i} = 8\pi R h D$) w granicy błędu cięciwowego siatki ($<1.5\%$),
   podczas gdy model płaski $\hat{\mathbf z}$ traci $68.1\%$ energii PMA i daje
   $E_{\mathrm i}^{(z)} \approx 0$ ($<10^{-4}\,|E_{\mathrm i}|$).
4. **Niewzajemność fal spinowych na nanorurce cylindrycznej
   (`TestCylindricalNanotubeSpinWaveNonReciprocity`, $R = 25\,\mathrm{nm}$,
   $m_{\mathrm{az}} = \pm 2$, $k_z = 40\,\mathrm{\mu m^{-1}}$):** widmo własne
   wielokątnego pierścienia 3D wektorów kartezjańskich z osiowym czynnikiem Blocha
   $e^{i k_z \Delta z}$ zbiega z rzędem drugim $O(N_\varphi^{-2})$ (redukcja błędu
   $3.99\times$ przy podwajaniu $N_\varphi$: $48 \to 96 \to 192 \to 384$, błąd
   przy $N_\varphi = 384$ poniżej $3\times 10^{-4}$) do wzoru analitycznego
   {eq}`eq-curv-nanotube-dispersion-splitting`.
5. **Zbieżność na otwartym łuku kołowym BVP (`TestCurvedArcRohartThiavilleConvergenceFdmVsFem`,
   $R = 40\,\mathrm{nm}$, $h = 4\,\mathrm{nm}$, $\Phi_0 = \pi/4$, $A = 13\,\mathrm{pJ/m}$,
   $K_{u1} = 0.6\,\mathrm{MJ/m^3}$, $D = 0.8\,\mathrm{mJ/m^2}$):** porównanie
   z dokładnym rozwiązaniem cienkopowłokowego równania {eq}`eq-curv-arc-bvp`
   (`scipy.integrate.solve_bvp`, `tol=1e-9`; błąd asymptotyczny skończonej
   grubości 3D jest rzędu $(h/R)^2 \sim 10^{-2} \implies \delta\Theta \sim 8\times 10^{-4}\,\mathrm{rad}$)
   daje ścisłą hierarchię błędu średniokwadratowego profilu $\Theta(\varphi)$:

   | Model i dyskretyzacja | Błąd RMS $\Theta(\varphi)$ [$\mathrm{rad}$] | Błąd RMS [$^\circ$] | Krotność poprawy względem modelu stałej osi |
   |---|---:|---:|---:|
   | Stała oś wierzchołkowa $+\hat{\mathbf e}_x$ (błąd braku krzywoliniowości) | $4.347\times 10^{-1}$ | $24.91^\circ$ | $1.0\times$ |
   | Schodkowy FDM Bond-Moriya ($\Delta x = 2\,\mathrm{nm}$) | $8.971\times 10^{-3}$ | $0.514^\circ$ | $48.5\times$ |
   | Cut-cell SDF FDM Bond-Moriya ($\Delta x = 2\,\mathrm{nm}$) | $4.075\times 10^{-3}$ | $0.233^\circ$ | $106.7\times$ |
   | Konforemny P1 `tet4` FEM CSR ($N_\varphi = 24$) | $2.976\times 10^{-3}$ | $0.171^\circ$ | $146.1\times$ |
   | Konforemny P1 `tet4` FEM CSR ($N_\varphi = 48$) | $7.944\times 10^{-4}$ | $0.046^\circ$ | $547.2\times$ |

6. **Regresyjne testy pułapek zewnętrznych solverów (`TestExternalSolverCurvilinearPitfalls`):**
   potwierdzono numerycznie osobliwość średniej harmonicznej (`mumax+`, `magnum.np`),
   brak samosprzężoności zamrożonego operatora na siatce kartezjańskiej (`BORIS`
   `viDMExchange`) oraz fałszywą anizotropię Formy B (`TetraX`).

7. **Natywne testy produkcyjne Rust, C++/MFEM, CUDA oraz `compute-sanitizer` (RTX 4080 SUPER):**
   - `fullmag-engine` (`crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs`, 448/448 testów PASS): zgodność bitowa Bond-Moriya z istniejącym szablonem $+\hat{\mathbf z}$ oraz ścisła tożsamość wariacyjna z cut-cell na krzywoliniowym polu $\mathbf d_i$;
   - `fullmag-plan` (`crates/fullmag-plan/src/tests/material_audit_fdm.rs`, 764/764 testów PASS): wydrążona powłoka sferyczna `Difference(Sphere, Sphere)` (radialna oś PMA + `dmi_vector_field` + symetria i izolacja próżni `face_link`), odrzucenie `degenerate_normal_field` na pełnej kuli, blokada FP32 `spatial_material_requires_fp64` oraz normalizacja `vector_function`;
   - `backends/fdm/tests/curvilinear_dmi_cuda_runtime.cpp` na **NVIDIA GeForce RTX 4080 SUPER** (`PASS: fdm_curvilinear_dmi_cuda_runtime`, `compute-sanitizer --tool memcheck`: `ERROR SUMMARY: 0 errors`): flaga `FULLMAG_FDM_CAPABILITY_CURVILINEAR_DMI_V1`, blokada FP32, parytet legacy $+\hat{\mathbf z}$ vs Bond-Moriya ($<10^{-13}$), zgodność sumy objętościowej `EDEN_DMI` z `dmi_energy_joules` ($<10^{-13}$) oraz pochodna wariacyjna $\mathbf H = -\delta E/\delta\mathbf m$;
   - `backends/fem/tests/curvilinear_dmi_contract.cpp` + regresja `cuda_csr_dmi_prism_contract.cpp` na **NVIDIA GeForce RTX 4080 SUPER** (`PASS: fem_curvilinear_dmi_contract`, `compute-sanitizer --tool memcheck`: `ERROR SUMMARY: 0 errors`, `FEM cuda_csr_dmi_prism_contract PASS`): walidacja `degenerate_normal_field`, antysymetria CSR, pochodna wariacyjna ($<10^{-12}$), 964-węzłowa powłoka sferyczna `prism6` zgodna z $8\pi R h D$ w granicy $<3\%$ oraz parytet CPU↔GPU ($<10^{-12}$).

(limitations)=
## 11. Ograniczenia i prace odroczone

1. **Elementy izoparametryczne wyższego rzędu (`SetCurvature(2)`).** Obecne i
   planowane w pierwszej fazie siatki FEM używają afinicznych/wieloliniowych
   elementów pierwszego rzędu geometrii (`tet4`, `prism6`, `pyramid5`, `hex8`) z
   kontrolą cięciwową `curvature_factor` z noty `0105`. Izoparametryczne
   zakrzywione elementy geometryczne P2 pozostają pracą odroczoną.
2. **Ogólny 9-składowy tensor Lifshitza $D_{ijk}(\mathbf r)$ oraz krzywoliniowe $D_{2d}$.**
   Niniejsza specyfikacja obejmuje krzywoliniowe interfejsowe DMI ($C_{nv}$,
   parametryzowane przez $\mathbf d(\mathbf r) = D(\mathbf r)\hat{\mathbf n}(\mathbf r)$)
   oraz niezmiennicze względem obrotów $SO(3)$ Bulk DMI ($T/O$). Ogólny tensor
   9-składowy i krzywoliniowe $D_{2d}$ zależne od pełnej triady krystalicznej
   $\{\mathbf c_1(\mathbf r),\mathbf c_2(\mathbf r),\mathbf c_3(\mathbf r)\}$
   zostaną wyspecyfikowane osobno po wprowadzeniu przestrzennych osi kubicznych.
3. **Dynamiczna aktualizacja $\hat{\mathbf n}(\mathbf r, t)$ przy skończonych deformacjach.**
   W obecnej elastodynamice obrót normalnej Nansona `shape_normal` jest liniowy
   względem $\nabla\mathbf u$ wokół stałego $\mathbf n_0$. Pełne sprzężenie
   krzywoliniowego iDMI z dużymi ugięciami mechanicznymi powłok w czasie
   rzeczywistym wymaga przebudowy wag $\mathbf d_{ij}^{\mathrm{int}}(t)$ i jest
   odroczone.
4. **Redukcja 2D manifold surface-FEM.** Fullmag rozwiązuje pełne 3D powłoki o
   skończonej grubości $h > 0$ (co zachowuje dokładną trójwymiarową magnetostatykę
   Poissona P2 oraz FEM/BEM Fredkina–Koehlera bez lokalnego przybliżenia dipolowego
   cienkiej powłoki). Czysto dwuwymiarowe siatki powierzchniowe w $\mathbb R^3$
   pozostają poza bieżącym zakresem.

(scientific-bibliography)=
## 12. Bibliografia naukowa

1. Y. Gaididei, V. P. Kravchuk i D. D. Sheka,
   “Curvature Effects in Thin Magnetic Shells,”
   *Physical Review Letters* **112**, 257203 (2014),
   [doi:10.1103/PhysRevLett.112.257203](https://doi.org/10.1103/PhysRevLett.112.257203).
2. D. D. Sheka, V. P. Kravchuk i Y. Gaididei,
   “Curvature effects in statics and dynamics of low dimensional magnets,”
   *Journal of Physics A: Mathematical and Theoretical* **48**, 125202 (2015),
   [doi:10.1088/1751-8113/48/12/125202](https://doi.org/10.1088/1751-8113/48/12/125202).
3. R. Streubel, P. Fischer, F. Kronast, V. P. Kravchuk, D. D. Sheka, Y. Gaididei,
   O. G. Schmidt i D. Makarov,
   “Magnetism in curved geometries,”
   *Journal of Physics D: Applied Physics* **49**, 363001 (2016),
   [doi:10.1088/0022-3727/49/36/363001](https://doi.org/10.1088/0022-3727/49/36/363001).
4. D. D. Sheka, O. V. Pylypovskyi, P. Landeros, Y. Gaididei, A. Kákay i D. Makarov,
   “Nonlocal chiral symmetry breaking in curvilinear magnetic shells,”
   *Communications Physics* **3**, 128 (2020),
   [doi:10.1038/s42005-020-0387-2](https://doi.org/10.1038/s42005-020-0387-2).
5. V. P. Kravchuk, D. D. Sheka, R. Streubel, D. Makarov, O. G. Schmidt i Y. Gaididei,
   “Out-of-surface vortices in spherical shells,”
   *Physical Review B* **85**, 144433 (2012),
   [doi:10.1103/PhysRevB.85.144433](https://doi.org/10.1103/PhysRevB.85.144433).
6. V. P. Kravchuk, U. K. Rößler, O. M. Volkov, D. D. Sheka, J. van den Brink,
   D. Makarov, H. Fuchs, H. Fangohr i Y. Gaididei,
   “Topologically stable magnetization states on a spherical shell: Curvature-stabilized skyrmions,”
   *Physical Review B* **94**, 144402 (2016),
   [doi:10.1103/PhysRevB.94.144402](https://doi.org/10.1103/PhysRevB.94.144402).
7. J. A. Otálora, M. Yan, H. Schultheiss, R. Hertel i A. Kákay,
   “Curvature-Induced Asymmetric Spin-Wave Dispersion,”
   *Physical Review Letters* **117**, 227203 (2016),
   [doi:10.1103/PhysRevLett.117.227203](https://doi.org/10.1103/PhysRevLett.117.227203).
8. R. A. Gallardo, P. Alvarado-Seguel i P. Landeros,
   “Curvilinear spin-wave dynamics beyond the thin-shell approximation: Magnetic nanotubes as a case study,”
   *Physical Review B* **105**, 104435 (2022),
   [doi:10.1103/PhysRevB.105.104435](https://doi.org/10.1103/PhysRevB.105.104435).
9. B. A. Mimica-Figari, P. Landeros i R. A. Gallardo,
   “Dzyaloshinskii-Moriya interaction and dipole-exchange curvature effects on the spin-wave spectra of magnetic nanotubes,”
   *Physical Review B* **112**, 024421 (2025),
   [doi:10.1103/8b55-79md](https://doi.org/10.1103/8b55-79md).
10. B. Mimica-Figari, F. Brevis, D. Cortés-Ortuño, R. A. Gallardo i P. Landeros,
    “Asymmetric reversal and quantized helical modes in ultrathin magnetic nanotubes with interfacial Dzyaloshinskii-Moriya interaction,”
    *Physical Review B* **114**, 034408 (2026),
    [doi:10.1103/gwp3-19n5](https://doi.org/10.1103/gwp3-19n5).
11. S. Rohart i A. Thiaville,
    “Skyrmion confinement in ultrathin film nanostructures in the presence of Dzyaloshinskii-Moriya interaction,”
    *Physical Review B* **88**, 184422 (2013),
    [doi:10.1103/PhysRevB.88.184422](https://doi.org/10.1103/PhysRevB.88.184422).
12. J. Mulkers, B. Van Waeyenberge i M. V. Milošević,
    “Effects of spatially engineered Dzyaloshinskii-Moriya interaction in ferromagnetic films,”
    *Physical Review B* **95**, 144401 (2017),
    [doi:10.1103/PhysRevB.95.144401](https://doi.org/10.1103/PhysRevB.95.144401).
13. C. J. García-Cervera i Z. Gimbutas,
    “Accurate numerical methods for micromagnetics simulations with general geometries,”
    *Journal of Computational Physics* **184**, 37–52 (2003),
    [doi:10.1016/S0021-9991(02)00014-1](https://doi.org/10.1016/S0021-9991(02)00014-1).
14. M. J. Donahue i R. D. McMichael,
    “Micromagnetics on Curved Geometries Using Rectangular Cells: Error Correction and Analysis,”
    *IEEE Transactions on Magnetics* **43**, 2878–2880 (2007),
    [doi:10.1109/TMAG.2007.892865](https://doi.org/10.1109/TMAG.2007.892865).

(source-code-index)=
## 13. Indeks kodu źródłowego

| Równanie / Kontrakt | Ścieżka | Symbol | Odpowiedzialność | Lane | Stan dowodu |
|---|---|---|---|---|---|
| Python API `InterfacialDMI` | `packages/fullmag-py/src/fullmag/model/energy.py` | `class InterfacialDMI` | publiczna walidacja `D` i `interface_normal` (stały wektor lub pole wektorowe) oraz lowering do `ProblemIR` | wspólny | `implemented_source_test` |
| Python API `Material` | `packages/fullmag-py/src/fullmag/model/structure.py` | `class Material` | kanoniczny właściciel bazowych parametrów `Ku1`, `Ku2`, `anisU` (wektor lub `MaterialParameterField`), `ku1_field`, `ku2_field` i `Dind` | wspólny | `implemented_source_test` |
| Zasób wektorowy `Sampled` | `packages/fullmag-py/src/fullmag/fields.py` | `sampled` | definicja 3-składowego pola spróbkowanego dla `anisotropy_axis` i `dmi_interface_normal` | wspólny | `implemented_source_test` |
| Deskryptor `surface_normal` | `packages/fullmag-py/src/fullmag/fields.py` | `surface_normal` | konstruktor pola normalnych powierzchni z wyborem `polarity` i 4-poziomowego `source` | wspólny | `implemented_source_test` |
| Deskryptor `vector_function` | `packages/fullmag-py/src/fullmag/model/field_function.py` | `vector_function` | konstruktor 3-składowego wyrażenia `field_expr.v1` dla osi anizotropii i normalnej DMI | wspólny | `implemented_source_test` |
| Wariant `EnergyTermIR` | `crates/fullmag-ir/src/study.rs` | `EnergyTermIR` | kanoniczna serializacja `InterfacialDmi` (`interface_normal` + `interface_normal_field`) w `ProblemIR` | wspólny | `implemented_source_test` |
| Struktura `MaterialIR` | `crates/fullmag-ir/src/model.rs` | `MaterialIR` | przechowywanie skalarnych parametrów anizotropii i DMI oraz pól `ku1_field`, `ku2_field`, `dind_field` w `ProblemIR` | wspólny | `implemented_source_test` |
| Plan materiałowy FDM | `crates/fullmag-ir/src/plan.rs` | `FdmMaterialIR` | komórkowe bufory `ku1_field`, `ku2_field`, `anisotropy_axis_field`, `dmi_vector_field` | FDM CPU/GPU | `implemented_source_test` |
| Plan FEM | `crates/fullmag-ir/src/plan.rs` | `FemPlanIR` | węzłowe bufory `anisotropy_axis_field`, `dind_field`, `dmi_interface_normal`, `dmi_normal_field` | FEM CPU/GPU | `implemented_source_test` |
| Geometria sub-cell FDM | `crates/fullmag-ir/src/plan.rs` | `BoundaryGeometryIR` | ułamki objętości $\vartheta_i$ i maskowane na próżni apertury ścianek $f_{i\to j}$ dla korekcji schodkowej T0+ | FDM CPU/GPU | `implemented_source_test` |
| Bramka normalnej FDM DMI | `crates/fullmag-plan/src/fdm.rs` | `fdm_supports_interfacial_dmi_normal` | wybór ścieżki $+\hat{\mathbf z}$ vs Bond-Moriya `dmi_vector_field` i bramka FP32 fail-closed | FDM CPU/GPU | `implemented_source_test` |
| 4-poziomowy potok normalnych | `crates/fullmag-plan/src/surface_normal.rs` | `resolve_surface_normal_points` | ewaluacja `analytic_sdf`, `cad_brep`, `mesh_harmonic` i jawnych pól z blokadą `degenerate_normal_field` | FDM/FEM | `implemented_source_test` |
| Kształty SDF T0+ | `crates/fullmag-plan/src/surface_normal.rs` | `build_curved_sdf_for_shape` | analityczne domknięcia SDF prymitywów zakrzywionych i powłok CSG dla cut-cell T0+ | FDM | `implemented_source_test` |
| Rozwiązywanie normalnej FEM DMI | `crates/fullmag-plan/src/fem.rs` | `resolve_interfacial_dmi_normal` | normalizacja i uzgodnienie stałego wektora lub pola `dmi_normal_field` w planie FEM | FEM CPU/GPU | `implemented_source_test` |
| Ewaluacja przestrzennych osi | `crates/fullmag-plan/src/material.rs` | `resolve_spatial_vector_parameter_for_owners` | rozwiązywanie i normalizacja komórkowych/węzłowych pól 3-wektorowych `anisotropy_axis` i `dmi_interface_normal` | FDM/FEM | `implemented_source_test` |
| Obliczanie apertur SDF | `crates/fullmag-plan/src/boundary_geometry.rs` | `compute_boundary_geometry` | kwadratura sub-cell $\vartheta_i$, symetryczne $f_{i\to j}$ z twardą izolacją próżni i $\delta_{i\to j}$ | FDM | `implemented_source_test` |
| Referencyjne iDMI FDM CPU | `crates/fullmag-engine/src/fdm/cpu/fields/dmi.rs` | `interfacial_dmi_field` | szablon $+\hat{\mathbf z}$ oraz zachowawczy operator Bond-Moriya {eq}`eq-curv-fdm-energy-field` z cut-cell | FDM CPU | `implemented_source_test` |
| Kernel Bond-Moriya FDM GPU | `backends/fdm/gpu/cuda/interactions/dmi_bond_moriya.cuh` | `bond_moriya_dmi_residual_fp64` | zachowawczy operator Bond-Moriya FP64 CUDA dla single-grid, multilayer, `EDEN_DMI` i PGBB | FDM GPU FP64 | `verified_gpu_runtime` |
| Test CUDA FDM Bond-Moriya | `backends/fdm/tests/curvilinear_dmi_cuda_runtime.cpp` | `main` | test runtime RTX 4080 SUPER + `compute-sanitizer` (`0 errors`) dla Bond-Moriya FP64 i blokady FP32 | FDM GPU FP64 | `verified_gpu_runtime` |
| Krzywoliniowe PMA FDM CPU | `crates/fullmag-engine/src/fdm/cpu/fields/anisotropy.rs` | `PreparedUniaxialAnisotropy` | punktowa ewaluacja równania {eq}`eq-curv-uniaxial-field` ze zmienną osią komórkową | FDM CPU | `implemented_source_test` |
| Krzywoliniowe PMA FDM GPU (3D single-grid) | `backends/fdm/gpu/cuda/interactions/demag_fp64.cu` | `anisotropy_field_fp64_kernel` | ewaluacja CUDA FP64 SoA `anis_u{x,y,z}` na pojedynczej siatce 3D | FDM GPU FP64 | `implemented_source_contract` |
| Krzywoliniowe PMA FDM GPU (multilayer) | `backends/fdm/gpu/cuda/interactions/multilayer_anisotropy.cu` | `multilayer_anisotropy_field_kernel` | ewaluacja CUDA FP64 znormalizowanych w plannerze buforów SoA `anis_u{x,y,z}` dla warstw v2 | FDM GPU FP64 | `implemented_source_contract` |
| Wymiana cut-cell T0+ FDM GPU | `backends/fdm/gpu/cuda/interactions/exchange_t0_fp64.cu` | `exchange_field_t0_fp64_kernel` | ważony aperturami $f_{i\to j}$ i ułamkiem $\vartheta_i$ operator wymiany {eq}`eq-curv-3d-exchange` z izolacją próżni | FDM GPU FP64 | `implemented_source_contract` |
| Słaby residual iDMI FEM | `backends/fem/src/dmi_weak_residual.cpp` | `dmi_accumulate_interfacial_residual` | bezpośrednia pierwsza wariacja {eq}`eq-curv-idmi-first-variation` w punktach kwadratury MFEM | FEM CPU/GPU | `implemented_source_test` |
| Setter pola normalnych FEM | `backends/fem/cpu/mfem/interactions/dmi.cpp` | `set_dmi_interface_normal_field` | walidacja (`degenerate_normal_field`), normalizacja i unieważnianie cache CSR dla `dmi_normal_field` | FEM CPU/GPU | `implemented_source_test` |
| Krzywoliniowe PMA FEM CPU | `backends/fem/cpu/mfem/interactions/anisotropy_uniaxial.cpp` | `compute_uniaxial_anisotropy_field` | węzłowa ewaluacja P1 `uniaxial_axis_{x,y,z}_field` i energii skupionej | FEM CPU | `implemented_source_test` |
| Projekcja CSR iDMI FEM CPU | `backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp` | `compute_interfacial_dmi_field` | ścieżka wykonawcza CSR SpMV, odcisk cache `dmi_normal_field` i kwadraturowa ścieżka rezerwowa P1 FEM CPU | FEM CPU | `implemented_source_test` |
| Normalne powierzchniowe FEM | `backends/fem/cpu/mfem/interactions/demag_fem_bem_surface.cpp` | `build_demag_boundary_surface` | ekstrakcja zewnętrznych normalnych geometrycznych trójkątów brzegowych `tri3` | FEM CPU/GPU | `implemented_source_test` |
| Krzywoliniowe PMA FEM GPU | `backends/fem/gpu/cuda/interactions/anisotropy/anisotropy_kernels.cu` | `uniaxial_anisotropy_field_energy_blocks_kernel` | kernel CUDA FP64 dla węzłowych osi `anisotropy_axis_{x,y,z}` z redukcją blokową | FEM GPU FP64 | `implemented_source_contract` |
| Montaż CSR DMI FEM | `backends/fem/gpu/cuda/interactions/dmi/dmi_csr_operator.cpp` | `build_gpu_dmi_csr_from_mfem` | kwadraturowy montaż antysymetrycznych wektorów krawędziowych CSR $\mathbf d_{ij}$ {eq}`eq-curv-fem-csr-edge-vector` (`order=2` `tet4`, `order=3` `prism6`/`pyramid5`/`hex8`) | FEM CPU/GPU | `verified_gpu_runtime` |
| Kernel SpMV CSR DMI FEM GPU | `backends/fem/gpu/cuda/interactions/dmi/dmi_csr_kernels.cu` | `dmi_csr_field_energy_kernel` | wykonywanie równania {eq}`eq-curv-fem-csr-runtime` na GPU bez zmian dla krzywoliniowego CSR | FEM GPU FP64 | `verified_gpu_runtime` |
| Test kontraktowy FEM CPU/GPU | `backends/fem/tests/curvilinear_dmi_contract.cpp` | `make_prism6_spherical_shell` | test MFEM CPU + RTX 4080 SUPER GPU + `compute-sanitizer` (`0 errors`) na `tet4` i 964-węzłowej sferze `prism6` | FEM CPU/GPU | `verified_gpu_runtime` |
| Model UI pól krzywoliniowych | `apps/control-room/src/modules/inspector/inspectors/objects/curvilinearNormalField.ts` | `function parseCurvilinearVectorField` | kanoniczny model szkicu i serializacji `Uniform`/`Surface normal`/`Vector fn`/`Sampled` w Control Room UI | UI | `implemented_source_test` |
| Prototyp i weryfikacja FDM Bond-Moriya | `scripts/test_curvilinear_geometries_physics_analytics.py` | `fdm_curvilinear_bond_moriya_field_and_energy` | referencyjna realizacja i testy równań {eq}`eq-curv-fdm-bond-moriya-vector`–{eq}`eq-curv-fdm-energy-field` | FDM weryfikacja | `verified_analytical_and_numerical_test` |
| Prototyp i weryfikacja FEM CSR 3D | `scripts/test_curvilinear_geometries_physics_analytics.py` | `assemble_fem_tet4_curvilinear_operators` | referencyjna realizacja kwadraturowa równania {eq}`eq-curv-fem-csr-edge-vector` na sferze i łuku 3D | FEM weryfikacja | `verified_analytical_and_numerical_test` |
| Kontrakt dyskretyzacji | `docs/physics/1060-curvilinear-geometries-surface-normal-anisotropy-and-dmi.md` | `DOC-ANCHOR:discrete-realization` | kanoniczna specyfikacja 4-poziomowego potoku normalnych i operatorów krzywoliniowego iDMI | wspólny | `planned_contract` |
