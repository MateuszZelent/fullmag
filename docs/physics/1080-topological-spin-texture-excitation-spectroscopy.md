# 1080 — Spektroskopia wzbudzeń vorteksów, skyrmionów i tekstur topologicznych (klasyfikacja modów, równanie Thielego, 3MS i eksport PPTX)

- **Status:** planowany kontrakt fizyczny i analityczny do zatwierdzenia przed implementacją (`implemented_partial` dla istniejących prymitywów śledzenia i solverów źródłowych)
- **Data:** 2026-12-25
- **Właściciel kontraktu:** Fullmag core physics / Analyze Studio
- **Powiązane noty fizyczne:** [0600 — Mody własne FEM](0600-fem-eigenmodes-linearized-llg.md), [0700 — Liniaryzowana LLG w dziedzinie częstotliwości](0700-frequency-domain-linearized-llg.md), [0842 — Zachowawcze mody nieliniowe](0842-conservative-nonlinear-spin-wave-eigenmodes.md), [0843 — Driven-FRC](0843-driven-nonlinear-frequency-response-frc.md), [0844 — Stabilność Floqueta](0844-fem-periodic-orbit-floquet-stability.md), [0853 — GPU orbity nieliniowe i Floquet](0853-fem-gpu-nonlinear-orbits-and-floquet.md), [0940 — Ładunek topologiczny](0940-topological-charge-observable.md), [1040 — Obserwable MTJ i diagnostyka vorteksów](1040-mtj-electrical-observables-spin-diode-and-vortex-diagnostics.md), [1081 — Detekcja i śledzenie tekstur](1081-magnetic-texture-detection-and-tracking.md), [1082 — Sieci tekstur i dynamika kolektywna](1082-magnetic-texture-lattices.md), [1083 — Transport i rozpraszanie w falowodach](1083-waveguide-texture-transport-and-scattering.md)
- **Powiązane specyfikacje:** [Projekt nadrzędny](../superpowers/specs/2026-12-25-vortex-skyrmion-excitation-analysis-design.md), [Plan implementacji](../superpowers/plans/2026-12-25-magnetic-textures-plan.md), [35 — Magnetic Textures, API v2 i eksport PPTX](../specs/frontend-v2/35-topological-excitation-analysis-and-pptx-export.md)

(problem-statement)=
## 1. Domena fizyczna i cel analizy

Teksturę magnetyczną zlokalizowaną w nanostrukturze (vorteks magnetyczny, skyrmion Néela lub Blocha, antyskyrmion, bimeron, skyrmionium albo trójwymiarową tubę vorteksową/skyrmionową) charakteryzuje statyczny stan równowagi $\mathbf{m}_0(\mathbf{r})$ o jednostkowej długości $|\mathbf{m}_0(\mathbf{r})| = 1$ oraz bogate widmo wzbudzeń dynamicznych:

1. **Mod translacyjny / żyroskopowy** ($n_r = 0$, $|m| = 1$ dla vorteksu lub skyrmionu w potencjale pułapkującym),
2. **Mod oddychający** (*breathing mode*, $n_r \ge 0$, $m = 0$ — osiowo symetryczne zmiany promienia rdzenia),
3. **Mody azymutalne i radialne** ($n_r \ge 0$, $m \in \mathbb{Z} \setminus \{0\}$ — dublety `CW`/`CCW`, mody kwadrupolowe $|m| = 2$, heksagonalne $|m| = 3$, oraz mody *whispering gallery* o dużym $|m|$),
4. **Mody grubościowe / fleksuralne** ($n_z \ge 1$ — drgania giętne i fale Kelvina wzdłuż osi $z$ w grubych dyskach i tubach),
5. **Reżimy nieliniowe** (przesunięcie częstotliwości Slavina–Tiberkevicha, foldover Driven-FRC, rozpad trójmagnonowy 3MS, dynamiczne przełączanie polaryzacji rdzenia $V\text{–}AV$, bifurkacje Floqueta).

Niniejsza nota definiuje jeden kanoniczny model matematyczny łączący dane z trzech produktów solverów Fullmag: liniowego `modal_eigen`, wymuszonego `driven_response` (`Driven-FRC`) oraz nieliniowej dynamiki czasowej `.zarr`/`.h5` (w tym `floquet_stability`), a także zasady raportowania w prezentacjach `.pptx`.

(governing-equations)=
## 2. Równania rządzące i definicje obserwabli

### 2.1. Inwarianty topologiczne stanu równowagi

Dla statycznego pola znormalizowanej magnetyzacji $\mathbf{m}_0(\mathbf{r}) = (\sin\theta_0\cos\phi_0, \sin\theta_0\sin\phi_0, \cos\theta_0)$ na zorientowanej płaszczyźnie poprzecznej $\Sigma$ o współrzędnych biegunowych $(r, \varphi)$ względem środka rdzenia $\mathbf{R}_0$ definiujemy ładunek topologiczny $Q$ (zgodny z `0940`), wirowość $W$, polaryzację rdzenia $P$ i helikalność $\gamma_{\mathrm{hel}}$:

```{math}
:label: eq-1080-topological-invariants
Q = \frac{1}{4\pi}\int_{\Sigma} \mathbf{m}_0 \cdot \left(\frac{\partial \mathbf{m}_0}{\partial x} \times \frac{\partial \mathbf{m}_0}{\partial y}\right)\,\mathrm{d}x\,\mathrm{d}y,
\qquad
W = \frac{1}{2\pi}\oint_{\Gamma} \nabla \phi_0 \cdot \mathrm{d}\mathbf{l},
\qquad
P = \operatorname{sgn}\!\left(m_{0,z}(\mathbf{R}_0)\right),
\qquad
\gamma_{\mathrm{hel}} = \operatorname{arg}\!\left(\oint_{\Gamma} \mathrm{e}^{\mathrm{i}(\phi_0 - W\varphi)}\,\mathrm{d}\varphi\right).
```

Dla vorteksu $Q \approx \frac{1}{2}PW$ i $\gamma_{\mathrm{hel}} = \pm \pi/2$ odpowiada cyrkulacji $C = \operatorname{sgn}(\sin\gamma_{\mathrm{hel}})$. Dla skyrmionu ($|Q| \approx 1$) wartość $\gamma_{\mathrm{hel}} \in \{0, \pi\}$ identyfikuje typ Néela, a $\gamma_{\mathrm{hel}} \in \{-\pi/2, +\pi/2\}$ typ Blocha; dla antyskyrmionu $W = -1$.

### 2.2. Ciągła sferyczno-stereograficzna lokalna baza styczna, maskowanie biegunów i projekcja cylindryczna

Wokół znormalizowanego stanu równowagi $\mathbf{m}_0(\mathbf{r}) = (\sin\theta_0\cos\phi_0,\;\sin\theta_0\sin\phi_0,\;\cos\theta_0)$ (gdzie azymut $\varphi$ i $\phi_0$ są zorientowane względem prawoskrętnego układu przekroju $(\mathbf{e}_u, \mathbf{e}_v, \mathbf{n})$ z noty `0940`) zwykła baza sferyczna $(\mathbf{e}_\theta, \mathbf{e}_\phi)$ jest ortonormalna i prawoskrętna ($\mathbf{e}_\theta \times \mathbf{e}_\phi = \mathbf{m}_0$) poza biegunami $\theta_0 \in \{0, \pi\}$, lecz posiada osobliwość fazową w samym środku rdzenia oraz w nasyconym tle ferromagnetycznym ($\sin\theta_0 \to 0$). Aby wyeliminować nieokreślone skoki fazy $\operatorname{atan2}(0, 0)$, definiujemy równocześnie maskę wycinającą osobliwości biegunowe $\chi_{\mathrm{pole}}(\mathbf{r})$ (z progiem $\varepsilon_{\mathrm{pole}}$, domyślnie $10^{-3}$) oraz gładką w biegunie rdzenia $m_{0,z} = P \in \{+1, -1\}$ prawoskrętną bazę stereograficzną $(\mathbf{e}_1, \mathbf{e}_2, \mathbf{m}_0)$ otrzymaną przez minimalny obrót geodezyjny z bieguna $P\hat{\mathbf{z}}$ do $\mathbf{m}_0(\mathbf{r})$:

```{math}
:label: eq-1080-spherical-stereographic-basis
\mathbf{e}_\theta = (\cos\theta_0\cos\phi_0,\;\cos\theta_0\sin\phi_0,\;-\sin\theta_0),
\qquad
\mathbf{e}_\phi = (-\sin\phi_0,\;\cos\phi_0,\;0),
\qquad
\mathbf{e}_1 = P\cos\phi_0\,\mathbf{e}_\theta - \sin\phi_0\,\mathbf{e}_\phi,
\qquad
\mathbf{e}_2 = \sin\phi_0\,\mathbf{e}_\theta + P\cos\phi_0\,\mathbf{e}_\phi,
\qquad
\chi_{\mathrm{pole}}(\mathbf{r}) = \Theta\!\left(\sin\theta_0(\mathbf{r}) - \varepsilon_{\mathrm{pole}}\right).
```

W zapisie kartezjańskim składowe stereograficzne $\mathbf{e}_1 = \left(1 - \frac{m_{0,x}^2}{1 + P m_{0,z}},\;-\frac{m_{0,x}m_{0,y}}{1 + P m_{0,z}},\;-P m_{0,x}\right)$ oraz $\mathbf{e}_2 = \left(-P\frac{m_{0,x}m_{0,y}}{1 + P m_{0,z}},\;P\!\left(1 - \frac{m_{0,y}^2}{1 + P m_{0,z}}\right),\;-m_{0,y}\right)$ spełniają ściśle $\mathbf{e}_1 \times \mathbf{e}_2 = \mathbf{m}_0$, pozostają klasy $C^\infty$ w samym środku rdzenia ($\theta_0 = 0$ dla $P = +1$ lub $\theta_0 = \pi$ dla $P = -1$, gdzie $\mathbf{e}_1 \to \hat{\mathbf{x}}$ i $\mathbf{e}_2 \to P\hat{\mathbf{y}}$) i wymagają maskowania jedynie w otoczeniu antypodalnego bieguna tła $1 + P m_{0,z} < \varepsilon_{\mathrm{pole}}^2 / 2$. Dla zespolonego pola modu własnego lub piku FFT $\tilde{\mathbf{m}}(\mathbf{r})$ (w kanonicznej konwencji czasowej $\exp(+\mathrm{i}\omega t)$ z noty `0700`) definiujemy maskowaną projekcję sferyczną $\tilde{\psi}_{\mathrm{sph}}(\mathbf{r})$ oraz ciągłą projekcję stereograficzną $\tilde{\psi}(\mathbf{r})$ (powiązane poza biegunami dokładną transformacją cechowania $\tilde{\psi} = P\,\mathrm{e}^{\mathrm{i}P\phi_0}\tilde{\psi}_{\mathrm{sph}}$) i rozwijamy mod w szereg Fouriera po kącie $\varphi$ wokół $\mathbf{R}_0$ w warstwie $z$:

```{math}
:label: eq-1080-tangent-azimuthal-projection
\tilde{\psi}_{\mathrm{sph}}(\mathbf{r}) = \chi_{\mathrm{pole}}(\mathbf{r})\,\left[\mathbf{e}_\theta(\mathbf{r}) + \mathrm{i}\,\mathbf{e}_\phi(\mathbf{r})\right]\cdot\tilde{\mathbf{m}}(\mathbf{r}),
\qquad
\tilde{\psi}(\mathbf{r}) = \left[\mathbf{e}_1(\mathbf{r}) + \mathrm{i}\,\mathbf{e}_2(\mathbf{r})\right]\cdot\tilde{\mathbf{m}}(\mathbf{r}),
\qquad
c_m(r, z) = \frac{1}{2\pi}\int_{0}^{2\pi} \tilde{\psi}_{\mathrm{sph}}(r, \varphi, z)\,\mathrm{e}^{-\mathrm{i}m\varphi}\,\mathrm{d}\varphi,
\qquad
m_{\mathrm{lab},\pm} = m \pm W.
```

Dla osiowo symetrycznej tekstury równowagi $\phi_0(r, \varphi) = W\varphi + \gamma_{\mathrm{hel}}$ współczynniki $c_m(r, z)$ na maskowanej bazie sferycznej wyznaczają wewnętrzną azymutalną liczbę kwantową $m \in \mathbb{Z}$ w układzie tekstury bez mieszania modów przy zmianie kąta $\theta_0(r)$ na ścianie rdzenia, natomiast przejście cechowania $\mathrm{e}^{\pm\mathrm{i}\phi_0} = \mathrm{e}^{\pm\mathrm{i}\gamma_{\mathrm{hel}}}\mathrm{e}^{\pm\mathrm{i}W\varphi}$ do ciągłej bazy stereograficznej oraz laboratoryjnych składowych poprzecznych $\tilde{m}_x \pm \mathrm{i}\tilde{m}_y$ czyni relację przesunięcia $m_{\mathrm{lab},\pm} = m \pm W$ ściśle określoną. Jeżeli maskowanie biegunowe lub granica próbki wycinają fragment okręgu o promieniu $r$, klasyfikator zapisuje pokrycie kątowe pierścienia i odrzuca pierścienie z pokryciem poniżej wymaganego minimum ($0.75$) zamiast zgadywać brakujące sektory.

### 2.3. Czystość azymutalna, asymetria rotacyjna, indeks $n_z$ i lokalizacja rdzeniowa

Dla pierścienia radialnego $[R_{\min}, R_{\max}]$ wolnego od sąsiednich rdzeni (i po odfiltrowaniu promieni całkowicie zamaskowanych przez $\chi_{\mathrm{pole}} = 0$ przy $\theta_0 \in \{0, \pi\}$) wyznaczamy znormalizowane wagi harmonicznych $w_m$, czystość azymutalną $\Pi_m$, asymetrię rotacyjną $\mathcal{A}_{\mathrm{rot}}$ dla $|m| > 0$, wskaźnik lokalizacji rdzeniowej $\eta_{\mathrm{core}}$ (z aperturą $r_{\mathrm{ap}}$) oraz udział harmonicznych grubościowych $n_z$ na profilu pionowym o grubości $L_z$:

```{math}
:label: eq-1080-azimuthal-purity-and-rotary-sense
w_m = \frac{\int_{R_{\min}}^{R_{\max}} \lvert c_m(r)\rvert^2\,r\,\mathrm{d}r}{\sum_{k=-M_{\max}}^{M_{\max}} \int_{R_{\min}}^{R_{\max}} \lvert c_k(r)\rvert^2\,r\,\mathrm{d}r},
\qquad
\Pi_m = \max(w_m, w_m + w_{-m}\mathbf{1}_{\mathrm{st}}),
\qquad
\mathcal{A}_{\mathrm{rot}} = \frac{w_{-m} - w_{+m}}{w_{+m} + w_{-m}},
\qquad
\eta_{\mathrm{core}} = \frac{\int_{r \le r_{\mathrm{ap}}} \lvert \tilde{\mathbf{m}}\rvert^2\,\mathrm{d}V}{\int_{\Omega} \lvert \tilde{\mathbf{m}}\rvert^2\,\mathrm{d}V}.
```

Wartość $\mathbf{1}_{\mathrm{st}} \in \{0, 1\}$ wynosi $1$ dla fali stojącej ($|\mathcal{A}_{\mathrm{rot}}| < \tau_{\mathrm{st}}$), gdy mod jest superpozycją $\pm |m|$. W kanonicznej konwencji czasowej $\exp(+\mathrm{i}\omega t)$ (nota `0700`) fala $\operatorname{Re}[c_m \mathrm{e}^{\mathrm{i}(m\varphi + \omega t)}]$ ma stałą fazę dla $\mathrm{d}\varphi/\mathrm{d}t = -\omega/m$, dlatego (patrząc z $+z$): $m < 0$ odpowiada fali biegnącej przeciwnie do ruchu wskazówek zegara (`CCW`, $\mathcal{A}_{\mathrm{rot}} \to +1$), a $m > 0$ fali zgodnej z ruchem wskazówek zegara (`CW`, $\mathcal{A}_{\mathrm{rot}} \to -1$). Dla danych zapisanych w odwrotnej konwencji $\exp(-\mathrm{i}\omega t)$ (domyślnej w części funkcji `modeDiagnostics.ts`) znak $\mathcal{A}_{\mathrm{rot}}$ jest jawnie odwracany przez jawnie przekazywany parametr `phasorConvention`. Liczba kwantowa $n_r$ jest zliczana jako liczba istotnych zmian znaku / minimów węzłowych funkcji $c_{m^*}(r)$ w $(R_{\min}, R_{\max})$ powyżej domyślnego progu względnego $0.05\max|c_{m^*}(r)|$, a indeks grubościowy $n_z$ odpowiada dominującej kosinusowej składowej $\cos(n_z \pi z / L_z)$.

### 2.3.1. Rekonstrukcja fazowa z zapisanej historii FDM

Zarejestrowana odpowiedź czasowa pozwala wyznaczyć zespolony profil przestrzenny przy wskazanych częstotliwościach. Wspólny model najmniejszych kwadratów zawiera stałą i obie kwadratury każdego tonu. Czas odniesienia jest czasem pierwszej zapisanej klatki. Dla konwencji dodatniego wykładnika obowiązuje

```{math}
:label: eq-1080-recorded-fdm-phasors
\mathbf{m}(\mathbf{r},t) \simeq \mathbf{c}_0(\mathbf{r}) +
\sum_{j=1}^{J} \Re\left[\tilde{\mathbf{m}}_j(\mathbf{r})
 e^{\mathrm{i}2\pi f_j(t-t_0)}\right],\qquad
\tilde{\mathbf{m}}_j=\mathbf{a}_j-\mathrm{i}\mathbf{b}_j.
```

Dla konwencji ujemnego wykładnika fazor zastępuje się jego sprzężeniem zespolonym. Magnetyzacja jest bezwymiarowa, a fazor ma amplitudę szczytową. Nie jest normalizowany do jednostkowej normy przestrzennej. Klasyfikator wyznacza względne wagi harmonicznych z energii profilu. Wybrana klatka dostarcza pola odniesienia i położenia rdzenia, lecz sama nie potwierdza stanu równowagi. Wynik ma źródło `phase_reconstruction`. Odpowiedź wymuszona nie potwierdza istnienia modu własnego ani rozszczepienia dubletu.

Operacja `classify_modes` przyjmuje `parameters.recorded_modes` z polami `frequencies_hz` i `equilibrium_frame_index`. Pierwsze pole zawiera od 1 do 8 unikalnych dodatnich częstotliwości w Hz. Drugie jest indeksem klatki od zera. Przy automatycznym środku `track_id` musi wskazywać rdzeń obecny w tej klatce, a podany `frame_id` musi być zgodny z jej identyfikatorem. Ręczne pole i `rf_diagnostics` nie mogą być łączone z rekonstrukcją. Źródło musi zawierać pełną historię natywnego FDM z potwierdzonymi maską, właścicielem i okresowością. Obsługiwana jest płaszczyzna xy z dodatnią orientacją. Zapisany stan końcowy bez historii nie wystarcza.

Wymagane są fizyczne, rosnące i równomierne znaczniki czasu, co najmniej pięć próbek na okres najwyższej częstotliwości oraz cztery okresy najniższej. Odstęp częstotliwości musi wynosić co najmniej dwukrotność odwrotności długości okna. Sprawdzane są uwarunkowanie, energia sygnału, reszta dopasowania i szacowana moc szumu dla każdego tonu. Oszacowanie szumu zakłada niezależne próbki i nie stanowi testu istotności dla szumu skorelowanego. Limit wynosi 20 000 klatek i 512 MiB szacowanej pamięci roboczej. Dla okresowego FDM wymagany jest jawny pierścień całkowicie wewnątrz siatki, ponieważ interpolator nie zawija współrzędnych przez szew.

Wynik `summary.recorded_modes` przechowuje identyfikatory źródła i klatki, początek czasu, długość okna, rozdzielczość, uwarunkowanie, udział wyjaśnionej zmienności oraz jakości poszczególnych fazorów. Profile nie są przesyłane w JSON. FDM CPU i GPU dostarczają dane w tym samym formacie źródłowym. Ta ścieżka nie rekonstruuje profili FEM.

### 2.4. Rozszczepienie żyroskopowe dubletów i częstotliwość modu translacyjnego

Hybrydyzacja między żyroskopowym ruchem rdzenia a falami spinowymi azymutalnymi znosi degenerację par przeciwnie krążących modów $(n_r, +|m|)$ i $(n_r, -|m|)$ (Ivanov–Zaspel 2005; Guslienko–Slavin 2008). Definiujemy mierzalne rozszczepienie dubletu $\Delta f_{n_r, m}$ oraz analityczną granicę modu translacyjnego $f_{G_0}$ dla sztywności pułapkującej $\kappa$ i składowej żyrowektora $G_z$:

```{math}
:label: eq-1080-gyroscopic-doublet-splitting
\Delta f_{n_r, m} = \left\lvert f_{n_r, +m} - f_{n_r, -m} \right\rvert,
\qquad
f_{G_0} = \frac{\kappa}{2\pi \lvert G_z \rvert},
\qquad
G_z = -\frac{4\pi \mu_0 M_s L_z}{\gamma_0}\,Q.
```

Wartość $f_{G_0}$ pełni rolę referencyjnego oszacowania `ANALYTIC MODEL` dla vorteksu w dysku cylindrycznym i bezmasowego skyrmionu w pułapce harmonicznej.

### 2.5. Podatność kołowa i magnetyczny dychroizm kołowy (CD)

Dla wymuszonej odpowiedzi harmonicznej (`driven_response`) przekształcamy tensor podatności magnetycznej $\hat{\chi}(\omega)$ w płaszczyźnie $(x, y)$ do bazy polaryzacji kołowych $\hat{\mathbf{e}}_\pm = (\hat{\mathbf{x}} \pm \mathrm{i}\hat{\mathbf{y}})/\sqrt{2}$ i wyznaczamy stratną część podatności $\chi_\pm''(\omega) = -\operatorname{Im}\chi_\pm(\omega)$ (dodatnią dla rezonansowej absorpcji w konwencji $\exp(+\mathrm{i}\omega t)$, zob. nota `0700`) oraz współczynnik dychroizmu kołowego $\mathcal{D}_{\mathrm{CD}}(\omega)$ (Mochizuki 2012):

```{math}
:label: eq-1080-circular-dichroism-susceptibility
\chi_{\pm}(\omega) = \hat{\mathbf{e}}_{\pm}^\dagger \hat{\chi}(\omega)\hat{\mathbf{e}}_{\pm} = \frac{1}{2}\left[\chi_{xx}(\omega) + \chi_{yy}(\omega) \pm \mathrm{i}\left(\chi_{xy}(\omega) - \chi_{yx}(\omega)\right)\right],
\qquad
\chi_{\pm}''(\omega) = -\operatorname{Im}\chi_{\pm}(\omega),
\qquad
\mathcal{D}_{\mathrm{CD}}(\omega) = \frac{\chi_{-}''(\omega) - \chi_{+}''(\omega)}{\chi_{-}''(\omega) + \chi_{+}''(\omega)}.
```

W konwencji czasowej $\exp(+\mathrm{i}\omega t)$ wektor $\hat{\mathbf{e}}_-$ rotuje przeciwnie do ruchu wskazówek zegara (`CCW`), a $\hat{\mathbf{e}}_+$ zgodnie (`CW`), więc $\mathcal{D}_{\mathrm{CD}} \to +1$ oznacza absorpcję dominująco `CCW`, a $\mathcal{D}_{\mathrm{CD}} \to -1$ dominująco `CW`. Dychroizm kołowy jednoznacznie identyfikuje reguły wyboru polaryzacji RF: mody oddychające ($m = 0$) wzbudza pole prostopadłe $h_z$, natomiast mody obrotowe `CCW` i `CW` selektywnie wzbudzają składowe kołowe $\chi_-''$ i $\chi_+''$.

### 2.6. Masywne równanie Thielego i kąt Halla skyrmionu

Z trajektorii środka rdzenia $\mathbf{R}_c(t) = (X_c(t), Y_c(t))$ (uzyskanej z `extract_vortex_core_state` lub `track_skyrmion`) dokonujemy odwrotnej identyfikacji parametrów efektywnego równania ruchu Thielego z masą bezwładnościową $\mathcal{M}$, wektorem żyroskopowym $\mathbf{G} = G_z \hat{\mathbf{z}}$, tensorem dyssypacji $\mathcal{D}$, macierzą sztywności pułapkującej $\hat{\kappa}$, prędkością dryfu spinowego $\mathbf{u}_s$ i kątem Halla skyrmionu $\theta_{\mathrm{SkHE}}$ (Thiele 1973; Büttner et al. 2015):

```{math}
:label: eq-1080-massive-thiele-dynamics
\mathcal{M}\,\ddot{\mathbf{R}}_c + \mathbf{G} \times (\dot{\mathbf{R}}_c - \mathbf{u}_s) + \alpha \mathcal{D}\,(\dot{\mathbf{R}}_c - \mathbf{u}_s) + \hat{\kappa}\,\mathbf{R}_c = \mathbf{F}_{\mathrm{ext}}(t),
\qquad
\theta_{\mathrm{SkHE}} = \operatorname{atan2}(v_\perp, v_\parallel).
```

Przy ruchu ustalonym wywołanym prądem spinowym ($\ddot{\mathbf{R}}_c = \mathbf{0}$, $\hat{\kappa} = \mathbf{0}$, $\mathbf{F}_{\mathrm{ext}} = \mathbf{0}$) składowe prędkości $v_\parallel$ i $v_\perp$ względem $\mathbf{u}_s$ bezpośrednio określają $\theta_{\mathrm{SkHE}}$ oraz stosunek $G_z / (\alpha \mathcal{D})$. Ponieważ jednorodne równanie ruchu przy $\mathbf{F}_{\mathrm{ext}}(t) \equiv \mathbf{0}$ jest niezmiennicze względem wspólnego przeskalowania $(\mathcal{M}, G_z, \mathcal{D}, \hat{\kappa}) \mapsto \lambda(\mathcal{M}, G_z, \mathcal{D}, \hat{\kappa})$, pełna identyfikowalność bezwzględnych wartości w jednostkach SI ($\mathrm{kg}$, $\mathrm{N\,s\,m^{-1}}$, $\mathrm{N\,m^{-1}}$) wymaga ustalenia skali siły przez topologiczny żyrowektor $G_z = -(4\pi\mu_0 M_s L_z / \gamma_0)Q$ (dla cienkiej warstwy o zweryfikowanym $Q \neq 0$) albo przez niezależnie skalibrowaną siłę zewnętrzną $\mathbf{F}_{\mathrm{ext}}(t)$ o pełnym rzędzie i ograniczonym uwarunkowaniu macierzy regresji; w braku skali siły raportowane są wyłącznie identyfikowalne stosunki znormalizowane względem $\lvert G_z\rvert$ (`fit_regime = "normalized_ratios_only"`).

### 2.7. Nieliniowa krzywa grzbietowa i częstotliwość chwilowa Hilberta

Dla reżimów wysokich amplitud (auto-oscylacje STNO, foldover Driven-FRC w `0843` oraz swobodny zanik ring-down) opisujemy przesunięcie częstotliwości w formalizmie Slavina–Tiberkevicha przez współczynnik nieliniowości $N$ i bezwymiarową moc precesji $p$, a dla sygnału czasowego $s(t)$ przez sygnał analityczny Hilberta $s_a(t)$:

```{math}
:label: eq-1080-nonlinear-backbone-and-hilbert
\omega_{\mathrm{NL}}(p) = \omega_0 + N p,
\qquad
s_a(t) = s(t) + \mathrm{i}\,\mathcal{H}[s](t),
\qquad
f_{\mathrm{inst}}(t) = \frac{1}{2\pi}\frac{\mathrm{d}}{\mathrm{d}t}\operatorname{arg}\!\left(s_a(t)\right).
```

### 2.8. Rozpad trójmagnonowy (3MS) i bikoherencja

W dyskach vorteksowych i skyrmionowych powyżej progu mocy mod macierzysty (np. $(n_0, 0)$) ulega rozpadowi trójmagnonowemu na parę modów galerii szeptów (*whispering gallery magnons*, Schultheiss et al. 2019; Körber et al. 2020) spełniających zasady zachowania energii i momentu pędu. Koherencję fazową trójki $(f_1, f_2, f_1 + f_2)$ mierzymy estymatorem bikoherencji znormalizowanej $b^2(f_1, f_2) \in [0, 1]$ uśrednionym po $N_{\mathrm{seg}}$ oknach Welcha:

```{math}
:label: eq-1080-three-magnon-bicoherence
f_p = f_1 + f_2,
\qquad
m_0 = m_1 + m_2,
\qquad
b^2(f_1, f_2) = \frac{\left\lvert \left\langle S(f_1)\,S(f_2)\,S^*(f_1 + f_2) \right\rangle \right\rvert^2}{\left\langle \lvert S(f_1)\,S(f_2) \rvert^2 \right\rangle\,\left\langle \lvert S(f_1 + f_2) \rvert^2 \right\rangle}.
```

Wartość $b^2(f_1, f_2) \approx 1$ wskazuje na ścisłą blokadę fazową trójki częstotliwości, odróżniając ją od nieskorelowanego szumu lub niezależnych pików liniowych. Ponieważ deterministyczne wymuszenie wielotonowe lub nieliniowe harmoniczne wspólnego generatora RF ($H_{\mathrm{drive}}(t)$ zawierające składowe na $f_1, f_2$ i $f_1 + f_2$) również dają wysoką surową bikoherencję bez rzeczywistego rozpadu magnonowego, potwierdzenie kanału 3MS wymaga przejścia ochrony przed wspólnym wymuszeniem (*common-drive false-positive guard*): odrzucenia trójek, w których $f_1$ lub $f_2$ występują bezpośrednio w widmie sygnału wymuszającego $H_{\mathrm{drive}}(t)$ (wysoka koherencja liniowa odpowiedzi z napędem na częstotliwościach potomnych), weryfikacji progu istotności względem zrandomizowanych fazowo sygnałów kontrolnych z korektą na wielokrotne porównania oraz sprawdzenia przestrzennej reguły wyboru $m_0 = m_1 + m_2$ (w przeciwnym razie pik otrzymuje wyłącznie status `phase_coupled_candidate`).

Brak identyfikacji liczb azymutalnych któregokolwiek z trzech modów pozostawia
$ m_0 = m_1 + m_2 $ niesprawdzone. W takim przypadku wynik pozostaje kandydatem
ze sprzężeniem fazowym i nie otrzymuje flagi `confirmed_3ms`. Wysoka bikoherencja
w obecności bezpośrednio wzbudzanych częstotliwości potomnych również nie
potwierdza rozpadu. W analizie danych wymuszanych należy zachować sygnał napędu
lub jego częstotliwości oraz sposób wyznaczenia liczb azymutalnych. Brak danych
napędu, jawnego potwierdzenia symetrii osiowej lub kontroli surogatowej pozostawia
wynik kandydatem. Parametr `axisymmetric_symmetry_verified` oznacza deklarację
niezależnej weryfikacji symetrii przestrzennej. Sama bikoherencja i zgodność
indeksów $m$ nie wykluczają wspólnego wymuszenia.

Publiczny worker traktuje przestrzenne i czasowe tablice przekazane w
parametrach jako dane operatora. Same identyfikatory źródła nie wiążą tablic
z wybranym archiwum. Worker zachowuje wynik warunkowej kontroli w
`conditional_criteria_satisfied`, lecz do czasu niezależnego odczytu i
powiązania pól oraz napędu ze źródłem nie ustawia `confirmed_3ms`.
Bezpośrednie wywołanie estymatora przyjmuje dane i deklaracje od wywołującego.

Dla natywnego Zarr FDM opcja `parameters.recorded_3ms` wiąże sygnał
przestrzenny i napęd z tym samym wybranym źródłem i torem. Worker odczytuje
magnetyzację i `H_drive` z archiwum, sprawdza właściciela, maskę, geometrię,
fizyczną oś czasu, identyfikatory klatek i zgodność polaryzacji rdzenia.
Nie przyjmuje równocześnie ręcznych tablic sygnału, napędu ani identyfikatorów
dowodów. Skrót napędu jest obliczany z odczytanych wartości.

Wymagane pola `recorded_3ms` to `cell_indices_yx` (4–256 par indeksów
aktywnej siatki), `readout_weights` (bezwymiarowe wagi wektorowe [N,3]),
`modes` (1–16 hipotez z `frequency_hz` w Hz, całkowitym `m` i
bezwymiarowymi tablicami `real`, `imag` o wymiarach [N,3]), `helicity`
(−1 lub +1) oraz `equilibrium_frame_index` (indeks źródłowy od zera).
Odczyt jest iloczynem skalarnym pola i wag. Kształty modów są hipotezami
operatora, które porównuje się ze zmierzonym polem. Lokalna polaryzacja
kołowa powstaje w bazie stycznej do magnetyzacji referencyjnej. Znak fazy
odpowiada dodatniej konwencji wykładniczej transformaty odwrotnej FFT.
Klatka referencyjna nie musi być stanem równowagi.

Obsługiwany jest pełny, nieperiodyczny przekrój xy na kwadratowej siatce
jednowarstwowej, z maską i właścicielem potwierdzonymi przez źródło.
Tor musi pokrywać wszystkie klatki z jednolitą fizyczną osią czasu.
Liczba wartości przestrzennego sygnału nie przekracza miliona, a siatka
natywna ma najwyżej 100 000 komórek. Napęd musi mieć jeden wzorzec
przestrzenny w aktywnej warstwie. Brak `H_drive`, różne zegary, geometria,
wiele wzorców napędu lub stały niezerowy napęd uniemożliwiają ten test.

Kontrola obejmuje obrót maski o 90° i rozrzut składowych cylindrycznych
pola referencyjnego na próbkowanych pierścieniach. Symetria maski i pola
nie dowodzi ciągłej symetrii Hamiltonianu. Dlatego nawet dla powiązanego
źródła worker zachowuje wynik jako warunkowy, a `confirmed_3ms` pozostaje
fałszywe. `source_binding_verified` dotyczy odczytu danych, a
`conditional_criteria_satisfied` zakłada symetrię osiową. Pole napędu jest
tylko jednym kanałem wymuszenia. Inne mechanizmy i przyczynowość wymagają
niezależnej kontroli.

Opcja `parameters.recorded_readout` wiąże dowolny liniowy odczyt próbki
z tym samym natywnym archiwum FDM. Wymaga wyłącznie `cell_indices_yx`
(1–256 unikatowych par indeksów aktywnej warstwy) i `readout_weights`
(skończone, bezwymiarowe wagi wektorowe [N,3], przynajmniej jedna niezerowa).
Odczyt jest sumą iloczynów skalarnych magnetyzacji i wag. Obowiązują te same
ograniczenia liczby wartości, zgodności właściciela, maski, źródła, pełnego
toru i fizycznego zegara oraz kontroli zapisanego `H_drive` co dla
`recorded_3ms`. Wybór komórek nie musi być osiowosymetryczny. Rozmiary komórek w osiach
x i y mogą być różne. Worker nie
sprawdza kształtów modów ani reguły kątowej i nie wyznacza symetrii próbki.
Odczyt nie może być łączony z ręcznym sygnałem, dowodami lub `recorded_3ms`.
Wynik pozostaje kandydatem, a `confirmed_3ms` jest fałszywe.
`summary.bicoherence_evidence.signal_kind` wskazuje źródło sygnału jako
`track_x`, `track_y`, `supplied_signal`, `recorded_readout` albo
`recorded_3ms`. Dla odczytów z archiwum `recorded_source` zawiera
identyfikator i skrót treści źródła, wybór komórek i dane napędu.

Flaga `confirmed_3ms` oznacza kandydata z potwierdzoną zgodnością
widmową, przestrzenną i kontrolą napędu. Nie dowodzi przyczynowego
sprzężenia nieliniowego. Wymaga zgodnych kształtów modów i zmierzonego
pola przestrzennego, udokumentowanego napędu oraz kontroli surogatowej.
Zadeklarowane indeksy i zerowy sygnał napędu bez pochodzenia nie wystarczają.

Nakładka stabilności Driven-FRC wymaga zakończonego artefaktu
`fullmag.floquet_stability.v1` z manifestem i rekordami widma.
`validate_floquet_stability_data` stosuje tę samą kontrolę mnożników,
wykładników, błędów i rozdzielczości co `floquet_stability_crossings`.
Publiczny worker przyjmuje dane w `driven_frc.floquet_artifact` jako
`manifest` i listę `spectra`. Pole `orbit_identity` wskazuje SHA manifestu
orbity oraz indeks, częstotliwość, SHA certyfikatu punktu i SHA próbek fazowych
każdego dopasowanego punktu. Worker sprawdza zgodność z manifestem widma,
źródłowym etapem i skrótem fizyki. Powiązanie z manifestem orbity i jej
punktami deklaruje operator. Worker nie odczytuje niezależnie manifestu orbity.
Dla tej nakładki obsługiwany jest jeden sektor $\mathbf{q}=0$.
Znak w granicach rozdzielczości pozostaje nierozstrzygnięty. Przejście jest
przedziałem między kolejnymi rozstrzygniętymi znakami w kolejności kontynuacji.
Bez artefaktu punkty pozostają niezweryfikowane. Same wartości wzrostu
w dawnym polu `floquet_overlay` są odrzucane.


Dla ważonych próbek przestrzennych obliczamy udział energii projekcji na
dostarczony mod. Sumowanie obejmuje zaakceptowane segmenty tego samego
pomiaru, a sygnał skalarny musi odpowiadać wskazanemu odczytowi pola.

```{math}
:label: eq-1080-3ms-spatial-overlap
\eta = \frac{\sum_j |\sum_i w_i\mathbf{u}_i^*\cdot\mathbf{v}_{ji}|^2}
{(\sum_i w_i|\mathbf{u}_i|^2)(\sum_{j,i}w_i|\mathbf{v}_{ji}|^2)}.
```

Wymagany udział wynosi co najmniej 0,90 dla każdego z trzech modów.
Dla symetrii osiowej rzutujemy kształt na lokalną składową i sprawdzamy
czystość harmonicznej azymutalnej na pełnych pierścieniach. Brak pokrycia
pierścienia blokuje potwierdzenie. Dla sieci okresowej sprawdzamy wektor
falowy modulo wektor sieci odwrotnej z jawną tolerancją w radianach na metr.

```{math}
:label: eq-1080-3ms-reciprocal
\left|\mathbf{k}_p-\mathbf{k}_1-\mathbf{k}_2-\mathbf{G}\right|\leq \delta_k.
```

Dla zadeklarowanego obszaru okresowego sprawdzamy fazę translacji na parach
punktów o znanych położeniach. Pary muszą odpowiadać całkowitym okresom
sieci i generować pełną sieć translacji, co wyklucza aliasy superkomórki.
Sprawdzamy osobno zespolony profil
modu i zmierzone współczynniki Fouriera pola. Konwencja czasowa współczynników
jest dodatnia, a faza przestrzenna ma znak dodatni. Błąd jest maksimum
względnego niedopasowania po parach. Dla pola sumowanie po segmentach
poprzedza wyznaczenie błędu. Pary o zerowej amplitudzie nie potwierdzają fazy.

```{math}
:label: eq-1080-bloch-pair-error
\epsilon_{\mathrm B} = \max_{(i,j)} \frac{\left\|\|\mathbf{u}_j -
\mathrm{e}^{\mathrm{i}\mathbf{k}_{\mathrm B}\cdot\mathbf{R}_{ij}}\mathbf{u}_i\right\|\|}
{\sqrt{(\|\|\mathbf{u}_i\|\|^2+\|\|\mathbf{u}_j\|\|^2)/2}}.
```

Wektory translacji są różnicami współrzędnych wskazanych punktów w metrach.
`positions_m`, `translation_pairs` oraz `bloch_relative_tolerance` przekazuje
się łącznie w `mode_evidence`. Tolerancja jest bezwymiarowa, dodatnia i nie
większa niż 0,1. To kryterium zgodności numerycznej, bez interpretacji jako
niepewność pomiarowa. `periodic_symmetry_verified` wymaga jawnego potwierdzenia
okresowości badanego obszaru. Dla defektu lub niepełnego pokrycia nie wolno
zakładać symetrii całej próbki. Bez tych danych wynik pozostaje kandydatem.
`window` i `rng_seed` wybierają okno Welcha i ziarno kontroli surogatowej
także w workerze.

Wektory Blocha pochodzą z identyfikowanego rozwiązania modalnego. Zgodność
wektorów i kształtów nie wyznacza elementu macierzowego oddziaływania.
Brak danych o napędzie pozostawia pik kandydatem fazowym. Dane napędu
zmierzonego muszą zawierać zmienny sygnał, a kontrola wyłączonego napędu
wymaga zerowego zarejestrowanego sygnału i identyfikatora źródła.

---

(symbols-and-si-units)=
## 3. Tabela symboli i jednostek SI

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $\mathbf{m}(\mathbf{r},t)$ | Zapisana bezwymiarowa magnetyzacja zależna od położenia i czasu | $1$ |
| $\mathbf{c}_0$ | Stała składowa dopasowania czasowego | $1$ |
| $\mathbf{a}_j$ | Współczynnik kosinusowy tonu | $1$ |
| $\mathbf{b}_j$ | Współczynnik sinusowy tonu | $1$ |
| $\tilde{\mathbf{m}}_j$ | Zespolony fazor tonu o amplitudzie szczytowej | $1$ |
| $f_j$ | Częstotliwość tonu rekonstrukcji | $\mathrm{Hz}$ |
| $t_0$ | Czas pierwszej zapisanej klatki | $\mathrm{s}$ |
| $J$ | Liczba tonów wspólnego dopasowania | $1$ |
| $j$ | Indeks tonu rekonstrukcji | $1$ |
| $\mathbf{m}_0$ | Statyczny znormalizowany wektor magnetyzacji równowagi | $1$ |
| $\mathbf{r}$ | Trójwymiarowy wektor położenia | $\mathrm{m}$ |
| $x$ | Współrzędna kartezjańska w płaszczyźnie próbki | $\mathrm{m}$ |
| $y$ | Druga współrzędna kartezjańska w płaszczyźnie próbki | $\mathrm{m}$ |
| $z$ | Współrzędna osiowa wzdłuż grubości warstwy | $\mathrm{m}$ |
| $r$ | Promień biegunowy względem środka rdzenia tekstury | $\mathrm{m}$ |
| $\varphi$ | Kąt azymutalny w układzie biegunowym tekstury | $\mathrm{rad}$ |
| $\theta_0$ | Kąt polarny magnetyzacji równowagi względem osi $+z$ | $\mathrm{rad}$ |
| $\phi_0$ | Kąt azymutalny składowej płaszczyznowej równowagi | $\mathrm{rad}$ |
| $\Sigma$ | Zorientowana płaszczyzna poprzeczna całkowania ładunku | $\mathrm{m^2}$ |
| $\Gamma$ | Zamknięty kontur wokół rdzenia tekstury | $\mathrm{m}$ |
| $\mathrm{d}\mathbf{l}$ | Element długości wzdłuż konturu $\Gamma$ | $\mathrm{m}$ |
| $Q$ | Liczba skyrmionowa (ładunek topologiczny) | $1$ |
| $W$ | Wirowość tekstury magnetycznej | $1$ |
| $P$ | Polaryzacja rdzenia tekstury | $1$ |
| $\gamma_{\mathrm{hel}}$ | Helikalność tekstury magnetycznej | $\mathrm{rad}$ |
| $\mathbf{R}_0$ | Położenie statycznego środka rdzenia tekstury | $\mathrm{m}$ |
| $\mathbf{e}_\theta$ | Południkowy wektor sferycznej bazy stycznej poza biegunami | $1$ |
| $\mathbf{e}_\phi$ | Równoleżnikowy wektor sferycznej bazy stycznej poza biegunami | $1$ |
| $\mathbf{e}_1$ | Pierwszy wektor ciągłej stereograficznej bazy stycznej | $1$ |
| $\mathbf{e}_2$ | Drugi wektor ciągłej stereograficznej bazy stycznej | $1$ |
| $\chi_{\mathrm{pole}}$ | Maska wycinająca osobliwości biegunowe sferycznej bazy stycznej | $1$ |
| $\Theta$ | Funkcja skokowa Heaviside'a maskowania biegunowego | $1$ |
| $\varepsilon_{\mathrm{pole}}$ | Próg odcięcia kąta polarnego wokół biegunów $\theta_0 \in \{0, \pi\}$ | $1$ |
| $\tilde{\mathbf{m}}$ | Zespolona amplituda dynamicznego modu magnetyzacji | $1$ |
| $\tilde{\psi}_{\mathrm{sph}}$ | Zespolona projekcja modu na maskowaną sferyczną bazę styczną | $1$ |
| $\tilde{\psi}$ | Zespolona projekcja modu na ciągłą stereograficzną bazę styczną | $1$ |
| $c_m$ | Radialna amplituda harmonicznej cylindrycznej rzędu $m$ | $1$ |
| $m$ | Lokalna azymutalna liczba kwantowa modu | $1$ |
| $k$ | Pomocniczy indeks sumowania harmonicznych azymutalnych | $1$ |
| $m_{\mathrm{lab},\pm}$ | Azymutalna liczba kwantowa w układzie laboratoryjnym | $1$ |
| $R_{\min}$ | Wewnętrzny promień pierścienia analizy radialnej | $\mathrm{m}$ |
| $R_{\max}$ | Zewnętrzny promień pierścienia analizy radialnej | $\mathrm{m}$ |
| $M_{\max}$ | Maksymalny rząd rozwijanych harmonicznych azymutalnych | $1$ |
| $w_m$ | Znormalizowana waga energetyczna harmonicznej $m$ | $1$ |
| $\Pi_m$ | Czystość azymutalna modu | $1$ |
| $\mathbf{1}_{\mathrm{st}}$ | Wskaźnik klasyfikacji fali stojącej | $1$ |
| $\mathcal{A}_{\mathrm{rot}}$ | Asymetria rotacyjna między harmonicznymi $+m$ i $-m$ | $1$ |
| $r_{\mathrm{ap}}$ | Promień apertury lokalizacji rdzeniowej | $\mathrm{m}$ |
| $\eta_{\mathrm{core}}$ | Udział gęstości modu zlokalizowanej w rdzeniu | $1$ |
| $\Omega$ | Całkowita objętość magnetyczna próbki | $\mathrm{m^3}$ |
| $\mathrm{d}V$ | Element objętości próbki | $\mathrm{m^3}$ |
| $\Delta f_{n_r, m}$ | Rozszczepienie żyroskopowe dubletu azymutalnego | $\mathrm{Hz}$ |
| $f_{n_r, +m}$ | Częstotliwość modu z indeksem azymutalnym $+m$ | $\mathrm{Hz}$ |
| $f_{n_r, -m}$ | Częstotliwość modu z indeksem azymutalnym $-m$ | $\mathrm{Hz}$ |
| $f_{G_0}$ | Częstotliwość analityczna modu translacyjnego | $\mathrm{Hz}$ |
| $\kappa$ | Skalarna sztywność potencjału pułapkującego | $\mathrm{N\,m^{-1}}$ |
| $G_z$ | Składowa $z$ żyrowektora Thielego | $\mathrm{N\,s\,m^{-1}}$ |
| $\mu_0$ | Przenikalność magnetyczna próżni | $\mathrm{N\,A^{-2}}$ |
| $M_s$ | Magnetyzacja nasycenia materiału | $\mathrm{A\,m^{-1}}$ |
| $L_z$ | Grubość warstwy magnetycznej | $\mathrm{m}$ |
| $\gamma_0$ | Współczynnik żyromagnetyczny dla pola w $\mathrm{A\,m^{-1}}$ | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\chi_{\pm}$ | Składowe podatności w bazie polaryzacji kołowych | $1$ |
| $\chi_{\pm}''$ | Absorptywna część podatności kołowej ($-\operatorname{Im}\chi_\pm$ dla $\exp(+\mathrm{i}\omega t)$) | $1$ |
| $\chi_{xx}$ | Składowa diagonalna $xx$ tensora podatności | $1$ |
| $\chi_{yy}$ | Składowa diagonalna $yy$ tensora podatności | $1$ |
| $\chi_{xy}$ | Składowa pozadiagonalna $xy$ tensora podatności | $1$ |
| $\chi_{yx}$ | Składowa pozadiagonalna $yx$ tensora podatności | $1$ |
| $\omega$ | Częstotliwość kątowa wzbudzenia | $\mathrm{rad\,s^{-1}}$ |
| $\mathcal{D}_{\mathrm{CD}}$ | Współczynnik magnetycznego dychroizmu kołowego | $1$ |
| $\mathcal{M}$ | Efektywna masa bezwładnościowa rdzenia | $\mathrm{kg}$ |
| $\mathbf{R}_c$ | Chwilowe położenie rdzenia tekstury w czasie | $\mathrm{m}$ |
| $\mathbf{G}$ | Wektor żyroskopowy Thielego | $\mathrm{N\,s\,m^{-1}}$ |
| $\mathbf{u}_s$ | Efektywna prędkość dryfu prądu spinowego | $\mathrm{m\,s^{-1}}$ |
| $\alpha$ | Stała tłumienia Gilberta | $1$ |
| $\mathcal{D}$ | Efektywny tensor dyssypacji Thielego | $\mathrm{N\,s\,m^{-1}}$ |
| $\hat{\kappa}$ | Macierz sztywności potencjału pułapkującego | $\mathrm{N\,m^{-1}}$ |
| $\mathbf{F}_{\mathrm{ext}}$ | Zewnętrzna siła uogólniona działająca na rdzeń | $\mathrm{N}$ |
| $t$ | Czas fizyczny symulacji | $\mathrm{s}$ |
| $\theta_{\mathrm{SkHE}}$ | Kąt Halla skyrmionu | $\mathrm{rad}$ |
| $v_\perp$ | Składowa prędkości rdzenia prostopadła do napędu | $\mathrm{m\,s^{-1}}$ |
| $v_\parallel$ | Składowa prędkości rdzenia równoległa do napędu | $\mathrm{m\,s^{-1}}$ |
| $\omega_{\mathrm{NL}}$ | Nieliniowa częstotliwość kątowa zależna od mocy | $\mathrm{rad\,s^{-1}}$ |
| $\omega_0$ | Liniowa częstotliwość kątowa przy małej amplitudzie | $\mathrm{rad\,s^{-1}}$ |
| $N$ | Współczynnik nieliniowego przesunięcia częstotliwości | $\mathrm{rad\,s^{-1}}$ |
| $p$ | Bezwymiarowa moc precesji | $1$ |
| $s$ | Skalarny sygnał czasowy do transformacji Hilberta | $1$ |
| $s_a$ | Zespolony sygnał analityczny Hilberta | $1$ |
| $\mathcal{H}[s]$ | Transformata Hilberta sygnału $s$ | $1$ |
| $f_{\mathrm{inst}}$ | Chwilowa częstotliwość liniowa sygnału | $\mathrm{Hz}$ |
| $f_p$ | Częstotliwość modu macierzystego (pompy) w 3MS | $\mathrm{Hz}$ |
| $f_1$ | Częstotliwość pierwszego modu potomnego w 3MS | $\mathrm{Hz}$ |
| $f_2$ | Częstotliwość drugiego modu potomnego w 3MS | $\mathrm{Hz}$ |
| $m_0$ | Liczba azymutalna modu macierzystego (pompy) | $1$ |
| $m_1$ | Liczba azymutalna pierwszego modu potomnego | $1$ |
| $m_2$ | Liczba azymutalna drugiego modu potomnego | $1$ |
| $S$ | Krótkoczasowe widmo Fouriera w estymatorze bikoherencji | $1$ |
| $b^2$ | Znormalizowana bikoherencja trójmagnonowa | $1$ |
| $\eta$ | Ważony udział projekcji przestrzennej | $1$ |
| $w_i$ | Względna waga kwadratury | $1$ |
| $\mathbf{u}_i$ | Zespolony kształt modu | $1$ |
| $\mathbf{v}_{ji}$ | Zespolone pole widmowe segmentu | $1$ |
| $\mathbf{k}_p$ | Wektor falowy modu p | $\mathrm{rad\,m^{-1}}$ |
| $\mathbf{k}_1$ | Wektor falowy modu 1 | $\mathrm{rad\,m^{-1}}$ |
| $\mathbf{k}_2$ | Wektor falowy modu 2 | $\mathrm{rad\,m^{-1}}$ |
| $\mathbf{G}$ | Wektor sieci odwrotnej | $\mathrm{rad\,m^{-1}}$ |
| $\delta_k$ | Tolerancja wektora falowego | $\mathrm{rad\,m^{-1}}$ |
| $\epsilon_{\mathrm B}$ | Maksymalny względny błąd fazy translacji | $1$ |
| $\mathbf{u}_i$ | Zespolony wektor w pierwszym punkcie pary | $1$ |
| $\mathbf{u}_j$ | Zespolony wektor w drugim punkcie pary | $1$ |
| $\mathbf{k}_{\mathrm B}$ | Wektor falowy Blocha | $\mathrm{rad\,m^{-1}}$ |
| $\mathbf{R}_{ij}$ | Translacja między punktami pary | $\mathrm{m}$ |

---

(assumptions-and-validity)=
## 4. Założenia i granice ważności

1. **Jednoznaczność środka $\mathbf{R}_0$:** klasyfikacja cylindryczna $(n_r, m, n_z)$ jest ważna dla tekstur pojedynczych (vortex, skyrmion, antyskyrmion, skyrmionium) lub wyraźnie odseparowanego regionu wokół wskazanego rdzenia. Przy wykryciu wielu rdzeni (`multi_core_detected = True`) klasyfikator wymaga jawnego zawężenia `[R_min, R_max]` lub zwraca status `unsupported`.
2. **Brak zgadywania w geometriach silnie zaburzonych:** jeśli $\Pi_m < \Pi_{\min}$ (domyślnie `0.70`), np. na skutek hybrydyzacji narożnej w kwadracie lub antyprzecięcia dwóch gałęzi, mod otrzymuje status `hybrid_unclassified` wraz z listą top-3 udziałów $w_m$.
3. **Jednorodność próbkowania czasowego:** analiza bikoherencji 3MS, transformata Hilberta oraz dopasowanie Thielego wymagają ściśle równomiernego kroku $\Delta t_s$ (tolerancja jittera $\le 10^{-6}\Delta t_s$, jak w `spatial_fft.py`). Trajektorie adaptacyjne o zmiennym kroku muszą być najpierw jawnie przepróbkowane albo są odrzucane (`Validation errors`).
4. **Zakres ważności i identyfikowalność równania Thielego:** dopasowanie odwrotne zakłada sztywną lub quasi-sztywną teksturę (bez kolizji, rozpadu lub anihilacji rdzenia w analizowanym oknie czasowym) oraz liniową lub słabo nieliniową siłę przywracającą. Skoki pinningowe i kreacja par $V\text{–}AV$ przerywają okno dopasowania. Bezwzględne wartości $(\mathcal{M}, \mathcal{D}, \hat{\kappa})$ w jednostkach SI są wyznaczane wyłącznie wtedy, gdy skala siły jest zakotwiczona przez niezerowy ładunek topologiczny $Q \to G_z$ albo przez znaną siłę zewnętrzną $\mathbf{F}_{\mathrm{ext}}(t)$ przy dobrze uwarunkowanej macierzy regresji; bez skali siły algorytm zwraca jawnie wyłącznie znormalizowane stosunki parametrów.
5. **Konwencja fazora i maskowanie biegunów:** cały potok trzyma się kanonicznej konwencji czasowej $\exp(+\mathrm{i}\omega t)$ (nota `0700`), w której $m < 0$ oznacza rotację `CCW`, $m > 0$ oznacza `CW`, $\hat{\mathbf{e}}_-$ rotuje `CCW`, a dodatnia absorpcja mocy odpowiada $\chi_\pm'' = -\operatorname{Im}\chi_\pm > 0$. Relacja $m_{\mathrm{lab},\pm} = m \pm W$ obowiązuje dla osiowo symetrycznego profilu równowagi po zamaskowaniu osobliwości biegunowych $\sin\theta_0 < \varepsilon_{\mathrm{pole}}$ ($\theta_0 \in \{0, \pi\}$). Moduł `topologicalModes.ts` oraz API zawsze jawnie przekazują `phasorConvention`.
6. **Ochrona 3MS przed wspólnym wymuszeniem:** wysoka bikoherencja $b^2(f_1, f_2)$ na częstotliwościach obecnych bezpośrednio w widmie zewnętrznego pola wymuszającego $H_{\mathrm{drive}}(t)$ (lub jego trywialnych harmonicznych zegarowych) nie jest klasyfikowana jako spontaniczny rozpad trójmagnonowy 3MS.

---

(python-api)=
## 5. Publiczne API Python i przykład przepływu `# %%`

Kanoniczny scenariusz `fm.study(...)` generuje mody własne `Full2x2`, odpowiedź wymuszoną i opcjonalnie odpowiedź nieliniową `Driven-FRC`. Następnie warstwa `fullmag.analysis` wykonuje klasyfikację i eksport `.pptx`.

### 5.1. Wykonywalny wzorzec przepływu (`# %%`)

```python
# %% 1. Konfiguracja badania dysku magnetycznego z teksturą topologiczną
import fullmag as fm
from fullmag.analysis import compute_spatial_fft_mode_map, extract_vortex_core_state

study = fm.study("vortex_disk_excitation_spectroscopy")
study.engine("fem")
study.device("auto", precision="double")
study.mode("strict")

study.universe(
    mode="manual",
    size=(600e-9, 600e-9, 200e-9),
    center=(0.0, 0.0, 0.0),
    padding=(0.0, 0.0, 0.0),
)
disk = study.geometry(
    fm.Cylinder(radius=150e-9, height=20e-9, name="vortex_disk"),
    name="vortex_disk",
)
disk.Ms = 8.0e5
disk.Aex = 1.3e-11
disk.alpha = 0.008
disk.m = fm.init.texture.vortex(circulation=1, core_polarity=1)

study.demag(realization="poisson_robin")

# %% 2. Relaksacja, mody własne Full2x2 oraz para wymuszeń RF (h_x, h_y) dla tensora podatności
study.stages.add_relax(stage_id="relax", algorithm="projected_gradient_bb", max_steps=50_000, tolT=1e-7)
study.stages.add_eigenmodes(
    stage_id="eigen_vortex",
    operator="full_2x2",
    target="frequency_window",
    count=24,
    frequency_min=100e6,
    frequency_max=20e9,
    equilibrium_source="relax",
)
study.stages.add_frequency_response(
    stage_id="rf_drive_x",
    frequencies_hz=[float(f) for f in range(500_000_000, 15_000_000_000, 250_000_000)],
    excitation_field_au_per_m=(100.0, 0.0, 0.0),
    equilibrium_source="relax",
)
study.stages.add_frequency_response(
    stage_id="rf_drive_y",
    frequencies_hz=[float(f) for f in range(500_000_000, 15_000_000_000, 250_000_000)],
    excitation_field_au_per_m=(0.0, 100.0, 0.0),
    equilibrium_source="relax",
)

# %% 3. Kontrakt planowanej klasyfikacji modów i eksportu prezentacji PPTX
# Istniejące funkcje diagnostyczne: extract_vortex_core_state, compute_spatial_fft_mode_map
# Planowane rozszerzenia (M1-M2): classify_topological_modes, fit_thiele_trajectory,
# compute_three_magnon_bicoherence, export_topological_excitation_pptx
planned_analysis_config = {
    "center_mode": "auto_core",
    "m_max": 8,
    "n_r": 128,
    "n_phi": 256,
    "purity_threshold": 0.70,
    "standing_asymmetry_threshold": 0.20,
    "projection": "tangent_psi",
    "theme": "publication_light",
}
```

### 5.2. Wyczerpująca tabela parametrów publicznego API

(contract-1080-angular-harmonic-classifier)=
(contract-1080-thiele-inverse-fit)=
(contract-1080-bicoherence-3ms)=

| Parametr | Typ | Domyślny | Jednostka SI | Walidacja | Znaczenie | Wsparcie backendów | Destynacja `ProblemIR` |
|---|---|---|---|---|---|---|---|
| `TopologicalModeConfig.m_max` | `int` | `8` | $1$ | `1 <= m_max <= 24` | Maksymalny rząd harmonicznych azymutalnych w projekcji Fouriera | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.topological_modes.m_max` |
| `TopologicalModeConfig.n_r` | `int` | `128` | $1$ | `16 <= n_r <= 512` | Liczba próbek radialnych na siatce biegunowej | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.topological_modes.n_r` |
| `TopologicalModeConfig.n_phi` | `int` | `256` | $1$ | `32 <= n_phi <= 1024` | Liczba próbek azymutalnych na siatce biegunowej | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.topological_modes.n_phi` |
| `TopologicalModeConfig.purity_threshold` | `float` | `0.70` | $1$ | `0.0 <= purity_threshold <= 1.0` | Minimalna czystość azymutalna wymagana dla klasyfikacji | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.topological_modes.purity_threshold` |
| `TopologicalModeConfig.standing_asymmetry_threshold` | `float` | `0.20` | $1$ | `0.0 <= standing_asymmetry_threshold <= 1.0` | Próg asymetrii rotacyjnej oddzielający falę stojącą od CCW/CW | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.topological_modes.standing_asymmetry_threshold` |
| `TopologicalModeConfig.projection` | `str` | `"tangent_psi"` | $1$ | `"tangent_psi"` lub `"mz"` | Wybór pola projekcji na bazę harmonicznych cylindrycznych | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.topological_modes.projection` |
| `TopologicalModeConfig.aperture_radius_m` | `float` | `16.0e-9` | $\mathrm{m}$ | `aperture_radius_m > 0.0` | Promień apertury lokalizacji rdzeniowej i energii rdzenia | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.topological_modes.aperture_radius_m` |
| `ThieleFitConfig.window_samples` | `int` | `11` | $1$ | Nieparzysta liczba `>= 5` | Szerokość okna Savitzky–Golay do estymacji prędkości i przyspieszenia | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.thiele_fit.window_samples` |
| `compute_three_magnon_bicoherence.mode_evidence` | `Mapping` lub `None` | `None` | $1$ | Zgodność wymiarów, skończoność danych i jawne pochodzenie | Zmierzony odczyt pola, kształty modów i dane symetrii | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.bicoherence_3ms.mode_evidence` |
| `compute_three_magnon_bicoherence.drive_evidence` | `Mapping` lub `None` | `None` | $1$ | Zgodność wymiarów, skończoność danych i jawne pochodzenie | Pochodzenie i stan zarejestrowanego napędu | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.bicoherence_3ms.drive_evidence` |
| `BicoherenceConfig.segment_samples` | `int` | `256` | $1$ | `segment_samples >= 32` | Długość segmentu Welcha dla estymatora bikoherencji 3MS | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.bicoherence_3ms.segment_samples` |
| `PptxReportConfig.theme` | `str` | `"publication_light"` | $1$ | `"publication_light"` lub `"presentation_dark"` | Motyw kolorystyczny slajdów OOXML 16:9 | Platform-neutral OOXML | `postprocess_only:analysis.reports.pptx.theme` |

---

(problem-ir)=
## 6. Mapowanie do `ProblemIR` i provenance

Narzędzia klasyfikacji modów, dopasowania Thielego, bikoherencji 3MS i eksportu `.pptx` stanowią **czystą warstwę postprocessingu** i **nie wprowadzają nowych pól do fizycznego `ProblemIR`**. Wszystkie źródłowe obliczenia solverów używają istniejących wariantów `StudyIR`: `StudyIR::Relaxation`, `StudyIR::Eigenmodes` (`Full2x2`), `StudyIR::FrequencyResponse`, `StudyIR::NonlinearFrequencyResponse` (`hbm_s2`), `StudyIR::FloquetStability` oraz `StudyIR::TimeEvolution`.

| Element Python | Destynacja `ProblemIR` / kontrakt artefaktu | Normalizacja i provenance |
|---|---|---|
| `study.stages.add_eigenmodes(operator="full_2x2", ...)` | Istniejący `StudyIR::Eigenmodes` (`EigenOperatorIR::Full2x2`) | Zachowuje `equilibrium_source`, `k_sampling`, `requested_execution`, `resolved_execution` |
| `study.stages.add_frequency_response(...)` | Istniejący `StudyIR::FrequencyResponse` | Zachowuje wektor wymuszenia, konwencję fazora $\exp(+\mathrm{i}\omega t)$ i obserwable |
| `study.stages.add_nonlinear_frequency_response(...)` | Istniejący `StudyIR::NonlinearFrequencyResponse` (`NonlinearOrbitMethodIR::HbmS2`) | Zachowuje parametry PALC, liczbę harmonicznych i certyfikat residuum Gilberta |
| `study.stages.add_floquet_stability(...)` | Istniejący `StudyIR::FloquetStability` | Zachowuje `growth_sign_resolution_per_s` i sektory modulacji $\mathbf{q}$ |
| `TopologicalModeConfig.*`, `ThieleFitConfig.*`, `BicoherenceConfig.*`, `PptxReportConfig.*` | Poza fizycznym `ProblemIR` (`postprocess_only:analysis.*`) | Zapisywane w `DerivedDatasetRecipeRef`, sidecarze `.fullmag-analysis.json` oraz w notatkach JSON slajdów `.pptx` |

---

(round-trip-and-failure-semantics)=
## 7. Semantyka round-trip, `Requested intent`, `Resolved execution` i błędy

- **Requested intent:** każde żądanie klasyfikacji, dopasowania Thielego, bikoherencji lub eksportu `.pptx` zachowuje jawnie przekazane parametry użytkownika (`center_mode="auto_core"`, `m_max`, `purity_threshold`, `projection`, `theme`, `overwrite`) oraz żądane urządzenie dla ciężkiego etapu FFT/bikoherencji.
- **Resolved execution:** odpowiedź API i notatki prezentera `.pptx` zapisują faktycznie rozwiązany środek $\mathbf{R}_0$, rzeczywistą liczbę węzłów/komórek użytych w kwadraturze, dyskretyzację (`fdm` / `fem`), backend źródłowego biegu (`fdm_cpu` / `fdm_gpu` / `fem_cpu` / `fem_gpu`), precyzję (`double` / `single`), tryb (`strict` / `extended`) oraz klucz cache SHA-256. Wymuszone GPU na etapie źródłowym lub postprocessingu nie może wykonywać cichego fallbacku na CPU.
- **Validation errors:** niejednolity krok czasowy $\Delta t_s$ (jitter $> 10^{-6}\Delta t_s$), wartości `NaN`/`Inf` w polach, `r_min_m >= r_max_m`, `m_max < 1` lub `m_max > 24`, brak wymaganej siatki FEM dla bufora `FMVP v5`, parzysta liczba `window_samples` dla Savitzky–Golay, traversal ścieżek (`..`) lub próba nadpisania istniejącego `.pptx` bez `overwrite=true` kończą się jawnym błędem `400`/`409`/`422`.
- **Unsupported combinations:** klasyfikacja pojedynczego modalu przy `multi_core_detected=True` bez zawężenia pierścienia ROI, próba wyznaczenia `n_z` na polu ściśle dwuwymiarowym (`nz == 1`), obliczenie dychroizmu kołowego $\mathcal{D}_{\mathrm{CD}}$ bez obu pozadiagonalnych składowych $\chi_{xy}, \chi_{yx}$ (z pojedynczego wymuszenia liniowego), żądanie bezwzględnych parametrów SI równania Thielego bez skali siły ($Q = 0$ i brak skalibrowanego $\mathbf{F}_{\mathrm{ext}}$) oraz wymuszenie `analysis_device="gpu"` zwracają jawny stan `unsupported` lub `normalized_ratios_only` z dokładnym powodem (bez cichej aproksymacji). Generator `.pptx` działa w oparciu o czystą bibliotekę standardową ECMA-376 OOXML (`zipfile` + `xml.etree.ElementTree` + `matplotlib` + `Pillow`), nie wymagając `lxml` ani Windows COM.

---

(discrete-realization)=
## 8. Realizacja dyskretna w czterech torach obliczeniowych

| Solver | Urządzenie | Status | Realizacja danych źródłowych i planowanej analizy |
|---|---|---|---|
| **FDM** | **CPU** | `implemented_partial` | Zaimplementowane trajektorie referencyjne FP64, `extract_vortex_core_state`, `track_skyrmion`, `compute_spatial_fft_mode_map`, `compute_core_local_energy` i ładunek Berga–Lüschera (`0940`). Planowany klasyfikator biegunowy używa dwuliniowej interpolacji na regularnej siatce komórek w jednostkach SI. |
| **FDM** | **GPU** | `implemented_partial` | Zaimplementowana natywna ewolucja CUDA FP64, online `VortexCoreState`/`E_core` i akcelerowany `TrajectoryPipelineSpec` FFT/STFT. Planowana klasyfikacja $(n_r, m, n_z)$, bikoherencja 3MS i eksport `.pptx` operują na wynikowych polach i trajektoriach bez zmiany jąder LLG. |
| **FEM** | **CPU** | `implemented_partial` | Zaimplementowane natywne `Full2x2` `add_eigenmodes`, `add_frequency_response`, HBM-S2 `add_nonlinear_frequency_response` i `add_floquet_stability` (FP64). Planowany klasyfikator wykonuje projekcję $c_m(r)$ metodą kwadratury ważonej objętością/polem powierzchni elementów P1/P2 z `FMMT v2` + `FMVP v5`, bez fałszywej siatki kartezjańskiej. |
| **FEM** | **GPU** | `implemented_partial` | Zaimplementowane natywne przebiegi CUDA FP64, `driven_response` cuDSS (`1000`) oraz orbity HBM-S2 i mnożniki Floqueta (`0853`) w trybie `strict`. Planowana klasyfikacja modów i raport `.pptx` konsumują zapisane artefakty GPU z pełnym provenance urządzenia. |

---

(implementation-mapping)=
## 9. Mapa implementacji i planowanych modułów

Istniejące prymitywy w repozytorium służą jako bezpośrednia baza:

- **Śledzenie rdzenia vorteksu i skyrmionu:** `extract_vortex_core_state`, `track_vortex_core_subpixel`, `compute_orbit_metrics`, `track_skyrmion`.
- **FFT przestrzenne i energia rdzenia:** `compute_spatial_fft_mode_map`, `compute_core_local_energy`, `TrajectoryPipelineSpec`, `TrajectoryPostprocessResult`.
- **Nieliniowości i Floquet:** `solve_conservative_orbit`, `floquet_stability_crossings`, `suhl_pair_threshold`, `add_nonlinear_frequency_response`, `add_floquet_stability`.
- **Diagnostyka modów w Control Room:** `computeModeScalarField`, `computeVerbaKorberEllipticity`, `computeSymplecticInnerProduct`, `resolveEigenSpectrumContext`.
- **Nowe moduły pakietu `Magnetic Textures`:** `fullmag.analysis.topological_modes`, `fullmag.analysis.textures_driven`, `fullmag.analysis.thiele`, `fullmag.analysis.nonlinear_spectroscopy`, `fullmag.analysis.pptx_report` (bez-zależnościowy generator ECMA-376 OOXML bez `lxml`/COM), endpointy `crates/fullmag-api` (`/v2/analysis/textures/jobs`, `/v2/analysis/reports/pptx`, `/v2/sessions/current/analysis/textures/subscriptions` + WebSocket `/v2/sessions/current/events/ws`) opisane w `docs/specs/frontend-v2/35-topological-excitation-analysis-and-pptx-export.md` oraz ósmy moduł core `apps/control-room/src/modules/analysis-magnetic-textures/` (`id: "analysis.magnetic-textures"`, `order: 58`, zakładka `Modes`) korzystający wyłącznie ze współdzielonego `SpatialModeViewerPane`.

---

(validation)=
## 10. Strategia walidacji numerycznej i testów

W diagnostyce odpowiedzi na słaby impuls w warstwie 96 × 96 × 3 nm
porównujemy kontrolę bez napędu i wymuszenia wzdłuż $x$ oraz $y$. Wszystkie
trzy przebiegi muszą mieć ten sam współczynnik międzyfazowego DMI. Pierwsza
kontrola przy $D = 3{,}0$ mJ/m² utraciła skyrmion, więc nie wyznaczamy z niej
podatności. Oddzielny zestaw przy $D = 3{,}65$ mJ/m² podlega tym samym testom
ładunku, dryfu tła, uwarunkowania macierzy wymuszeń i zaniku odpowiedzi.
Dla 1 i 0,5 mT mierzymy każdą trójkę niezależnie. Częstotliwości,
które przeszły kontrolę obu serii, porównujemy za pomocą ilorazu normy
Frobeniusa różnicy zespolonych tensorów podatności i większej z ich norm.
Przy nierozróżnialnej od zera odpowiedzi iloraz pozostaje nieokreślony.
Próg 10% jest konfigurowalnym kryterium tego porównania. Dwie amplitudy nie
wystarczą do potwierdzenia liniowości w całym zakresie pól.
Przebieg wymuszony nie jest obliczeniem wartości własnych.

1. **Testy analityczne syntetycznych tekstur:** weryfikacja dokładnych wartości $(Q, W, P, C, \gamma_{\mathrm{hel}})$ dla vorteksu ($P=\pm 1, C=\pm 1$), skyrmionu Néela ($\gamma_{\mathrm{hel}}=0, \pi$), skyrmionu Blocha ($\gamma_{\mathrm{hel}}=\pm\pi/2$), antyskyrmionu ($W=-1$) oraz skyrmionium ($Q \approx 0$).
2. **Testy czystości i ortogonalności klasyfikatora $(n_r, m, n_z)$:** syntetyczne mody Bessela $J_m(\alpha_{m, n_r} r / R)\mathrm{e}^{\mathrm{i}m\varphi}\cos(n_z \pi z / L_z)$ na regularnej siatce FDM oraz niestrukturalnej siatce dysku FEM (oczekiwana czystość $\Pi_m > 0.99$, dokładne rozpoznanie `CCW`, `CW` oraz fali stojącej przy $|\mathcal{A}_{\mathrm{rot}}| < 0.05$).
3. **Test hybrydyzacji:** równa superpozycja modów $m=1$ i $m=2$ musi zostać oznaczona statusem `hybrid_unclassified` z jawnym udziałem $w_1 \approx 0.5, w_2 \approx 0.5$.
4. **Test odwrotnego dopasowania Thielego i identyfikowalności:** syntetyczna trajektoria całkująca równanie Thielego z zadanymi $(G_z, \mathcal{M}, \mathcal{D}, \hat{\kappa})$ musi zostać odzyskana z błędem względnym $< 10^{-3}$ na danych bezszumowych przy zakotwiczonym $G_z(Q)$ lub znanym $\mathbf{F}_{\mathrm{ext}}$, natomiast przypadek bez skali siły musi jawnie zwrócić wyłącznie znormalizowane stosunki `normalized_ratios_only`.
5. **Test bikoherencji 3MS i ochrony przed wspólnym wymuszeniem:** sygnał testowy zawierający fazowo sprzężoną trójkę $\cos(\omega_1 t) + \cos(\omega_2 t) + \cos((\omega_1+\omega_2)t + \phi_0)$ musi dawać $b^2(f_1, f_2) > 0.90$, sygnał o niezależnej losowej fazie $b^2 < 0.15$, natomiast sygnał napędzany wspólnym wielotonowym polem $H_{\mathrm{drive}}(t)$ na częstotliwościach $(f_1, f_2, f_1+f_2)$ musi zostać zatrzymany przez strażnika wspólnego wymuszenia bez fałszywego potwierdzenia 3MS.
6. **Test integralności `.pptx`:** kontrola ZIP/OOXML, liczby slajdów i notatek prezentera, zgodności sum SHA-256 osadzonych PNG, rozróżnienia etykiet `ui_capture` vs `data_render` oraz odrzucenia path-traversal (`..`).
7. **Status obecny:** testy dla istniejących modułów (`vortex.py`, `skyrmion.py`, `spatial_fft.py`, `nonlinear_eigenmodes.py`, `parametric_stability.py`, `modeDiagnostics.ts`) istnieją w repozytorium; testy nowych kontraktów (`M1`–`M5`) pozostają `NOT VERIFIED` do czasu zatwierdzenia dokumentacji i implementacji.

---

(limitations)=
## 11. Ograniczenia

- Bieżący dokument definiuje kontrakt spektroskopii dla zintegrowanego modułu `analysis.magnetic-textures` (zakładka `Modes`); kwalifikacja w zarządzanym środowisku Docker GPU oraz testy przeglądarkowe pozostają oznaczone jako `NOT VERIFIED` w `docs/validation/magnetic-textures/README.md`.
- Dla bimeronów i silnie eliptycznych tekstur płaszczyznowych definicja jednego promienia $r_{\mathrm{core}}$ i prostej symetrii cylindrycznej wymaga użycia układu głównych osi elipsy lub trybu `hybrid_unclassified`.
- Wykrywanie par $V\text{–}AV$ podczas dynamicznego przełączania polaryzacji wymaga wystarczająco krótkiego kroku zapisu klatek `.zarr` (rozdzielenie czasowe $\le 2\text{–}5\,\mathrm{ps}$).
- Kwalifikacja runtime GPU i testy przeglądarkowe Control Room nie zostały wykonane w Fazie 1 (wyłącznie dokumentacja).

---

(scientific-bibliography)=
## 12. Bibliografia naukowa

1. A. A. Thiele, *Steady-State Motion of Magnetic Domains*, Phys. Rev. Lett. **30**, 230 (1973), https://doi.org/10.1103/PhysRevLett.30.230
2. B. Berg, M. Lüscher, *Definition and statistical distributions of a topological number in the lattice O(3) $\sigma$-model*, Nucl. Phys. B **190**, 412 (1981), https://doi.org/10.1016/0550-3213(81)90568-X
3. K. Y. Guslienko, B. A. Ivanov, V. Novosad, Y. Otani, H. Shima, K. Fukamichi, *Eigenfrequencies of vortex state excitations in magnetic submicron-size disks*, J. Appl. Phys. **91**, 8037 (2002), https://doi.org/10.1063/1.1450816
4. B. A. Ivanov, C. E. Zaspel, *High Frequency Modes in Vortex-State Nanomagnets*, Phys. Rev. Lett. **94**, 027205 (2005), https://doi.org/10.1103/PhysRevLett.94.027205
5. B. Van Waeyenberge et al., *Magnetic vortex core reversal by excitation with short bursts of an alternating field*, Nature **444**, 461 (2006), https://doi.org/10.1038/nature05240
6. K. Y. Guslienko, A. N. Slavin, V. Tiberkevich, S.-K. Kim, *Dynamic Origin of Azimuthal Modes Splitting in Vortex-State Magnetic Dots*, Phys. Rev. Lett. **101**, 247203 (2008), https://doi.org/10.1103/PhysRevLett.101.247203
7. A. Slavin, V. Tiberkevich, *Nonlinear Auto-Oscillator Theory of Microwave Generation by Spin-Polarized Current*, IEEE Trans. Magn. **45**, 1875 (2009), https://doi.org/10.1109/TMAG.2008.2009935
8. M. Mochizuki, *Spin-Wave Modes and Their Intense Excitation Effects in Skyrmion Crystals*, Phys. Rev. Lett. **108**, 017601 (2012), https://doi.org/10.1103/PhysRevLett.108.017601
9. S.-Z. Lin, C. D. Batista, A. Saxena, *Internal modes of a skyrmion in the ferromagnetic state of chiral magnets*, Phys. Rev. B **89**, 024415 (2014), https://doi.org/10.1103/PhysRevB.89.024415
10. C. Schütte, M. Garst, *Magnon-skyrmion scattering in chiral magnets*, Phys. Rev. B **90**, 094423 (2014), https://doi.org/10.1103/PhysRevB.90.094423
11. F. Büttner et al., *Dynamics and inertia of skyrmionic spin structures*, Nature Phys. **11**, 225 (2015), https://doi.org/10.1038/nphys3234
12. V. P. Kravchuk, D. D. Sheka, U. K. Rößler, J. van den Brink, Y. Gaididei, *Spin eigenmodes of magnetic skyrmions*, Phys. Rev. B **97**, 064403 (2018), https://doi.org/10.1103/PhysRevB.97.064403
13. K. Schultheiss et al., *Excitation of Whispering Gallery Magnons in a Magnetic Vortex*, Phys. Rev. Lett. **122**, 097202 (2019), https://doi.org/10.1103/PhysRevLett.122.097202
14. L. Körber et al., *Nonlocal Stimulation of Three-Magnon Splitting in a Magnetic Vortex*, Phys. Rev. Lett. **125**, 207203 (2020), https://doi.org/10.1103/PhysRevLett.125.207203
15. R. Verba et al., *Theory of three-magnon interaction in a vortex-state magnetic nanodot*, Phys. Rev. B **103**, 014413 (2021), https://doi.org/10.1103/PhysRevB.103.014413

---

(source-code-index)=
## 13. Indeks kodu źródłowego i kotwic kontraktowych

| Plik | Symbol / Kotwica | Odpowiedzialność | Status |
|---|---|---|---|
| `packages/fullmag-py/src/fullmag/analysis/vortex.py` | `extract_vortex_core_state` | Ekstrakcja `(x_m, y_m, P, C, r_core)` bez uprzedzenia znaku `+m_z` | Istnieje |
| `packages/fullmag-py/src/fullmag/analysis/vortex_fit.py` | `track_vortex_core_subpixel` | Subpikselowe śledzenie rdzenia vorteksu | Istnieje |
| `packages/fullmag-py/src/fullmag/analysis/vortex_fit.py` | `compute_orbit_metrics` | Metryki orbity (promień, eliptyczność, częstość) | Istnieje |
| `packages/fullmag-py/src/fullmag/analysis/skyrmion.py` | `track_skyrmion` | Śledzenie skyrmionu z momentem gęstości ładunku $Q$ | Istnieje |
| `packages/fullmag-py/src/fullmag/analysis/spatial_fft.py` | `compute_spatial_fft_mode_map` | Pikselowe mapy amplitudy i fazy FFT | Istnieje |
| `packages/fullmag-py/src/fullmag/analysis/spatial_fft.py` | `compute_core_local_energy` | Całka lokalnej energii w ruchomej aperturze rdzenia | Istnieje |
| `packages/fullmag-py/src/fullmag/analysis/nonlinear_eigenmodes.py` | `solve_conservative_orbit` | Referencyjny korektor okresowych orbit nieliniowych | Istnieje |
| `packages/fullmag-py/src/fullmag/analysis/parametric_stability.py` | `floquet_stability_crossings` | Detekcja zmian znaku wykładników Floqueta | Istnieje |
| `packages/fullmag-py/src/fullmag/analysis/parametric_stability.py` | `validate_floquet_stability_data` | Wspólna kontrola certyfikatów widma i przejść | Postprocessing |
| `packages/fullmag-py/tests/test_texture_recorded_3ms_readout.py` | `test_recorded_readout_uses_selected_cells_without_symmetry_claim` | Regresja odczytu bez deklaracji symetrii | Postprocessing |
| `packages/fullmag-py/src/fullmag/analysis/textures/recorded_3ms.py` | `recorded_readout_evidence` | Odczyt liniowy bez kontroli symetrii i kształtów modów | Postprocessing |
| `packages/fullmag-py/src/fullmag/analysis/textures/recorded_3ms.py` | `_recorded_fields` | Wspólna kontrola źródła, toru, maski i zegara pól | Postprocessing |
| `packages/fullmag-py/src/fullmag/analysis/textures/recorded_3ms.py` | `recorded_3ms_evidence` | Powiązanie sygnału i napędu z natywnym archiwum FDM | Postprocessing |
| `packages/fullmag-py/src/fullmag/analysis/textures/recorded_3ms.py` | `_read_drive` | Kontrola zapisanego napędu i jego zegara | Postprocessing |
| `packages/fullmag-py/src/fullmag/analysis/textures/recorded_3ms.py` | `_sampled_symmetry` | Kontrola symetrii próbki i maski | Postprocessing |
| `packages/fullmag-py/src/fullmag/analysis/textures/worker.py` | `execute_texture_analysis_job` | Odróżnia warunkową kontrolę 3MS od potwierdzenia pochodzenia danych | Postprocessing |
| `packages/fullmag-py/src/fullmag/analysis/textures/worker.py` | `_driven_frc_analysis` | Powiązanie punktów Driven-FRC z widmem Floqueta | Postprocessing |
| `packages/fullmag-py/src/fullmag/analysis/parametric_stability.py` | `suhl_pair_threshold` | Próg parametryczny par 3- i 4-magnonowych | Istnieje |
| `packages/fullmag-py/src/fullmag/world.py` | `add_eigenmodes` | Publiczny etap liniowej analizy modalnej | Istnieje |
| `packages/fullmag-py/src/fullmag/world.py` | `add_frequency_response` | Publiczny etap wymuszonej odpowiedzi częstotliwościowej | Istnieje |
| `packages/fullmag-py/src/fullmag/world.py` | `add_nonlinear_frequency_response` | Publiczny etap Driven-FRC HBM-S2 | Istnieje |
| `packages/fullmag-py/src/fullmag/world.py` | `add_floquet_stability` | Publiczny etap analizy stabilności Floqueta | Istnieje |
| `crates/fullmag-api/src/schemas/analysis_extensions.rs` | `TopologicalChargeResourceV2` | Schemat API v2 ładunku topologicznego `0940` | Istnieje |
| `crates/fullmag-api/src/schemas/trajectory_postprocessing.rs` | `TrajectoryPipelineSpec` | Schemat żądania potoku postprocessingu `.zarr`/`.h5` | Istnieje |
| `crates/fullmag-api/src/schemas/trajectory_postprocessing.rs` | `TrajectoryPostprocessResult` | Schemat wyniku widma i modów przestrzennych | Istnieje |
| `apps/control-room/src/shared/domain/analysis/modeDiagnostics.ts` | `function computeModeScalarField` | Projekcje skalarne zespolonego modu (amplituda, faza, fazor, Stokes $s_3$) | Istnieje |
| `apps/control-room/src/shared/domain/analysis/modeDiagnostics.ts` | `function computeVerbaKorberEllipticity` | Współczynnik eliptyczności Verby–Körbera $E_\nu$ | Istnieje |
| `apps/control-room/src/shared/domain/analysis/modeDiagnostics.ts` | `function computeSymplecticInnerProduct` | Iloczyn symplektyczny Kreina dla modów LLG | Istnieje |
| `apps/control-room/src/modules/analysis-eigensolve/eigensolveModel.ts` | `function resolveEigenSpectrumContext` | Klasyfikacja kontekstu widma własnego (`k=0`, dyspersja, fixed $k$) | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/topological_modes.py` | `build_local_tangent_basis` | Ciągła sferyczno-stereograficzna baza styczna z maskowaniem biegunów $\theta_0 \in \{0, \pi\}$ | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/recorded_fdm_modes.py` | `reconstruct_recorded_fdm_modes` | Wspólna rekonstrukcja fazowa z natywnej historii FDM | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/topological_modes.py` | `classify_topological_modes` | Klasyfikator harmonicznych cylindrycznych $(n_r, m, n_z)$, czystości $\Pi_m$ i dubletów | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures_driven.py` | `compute_circular_dichroism_spectrum` | Dekompozycja helikalna $\chi_\pm''(\omega)$ i magnetyczny dychroizm kołowy $\mathcal{D}_{\mathrm{CD}}(\omega)$ | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/thiele.py` | `fit_thiele_trajectory` | Odwrotne dopasowanie równania Thielego z bramką identyfikowalności skali siły | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/nonlinear_spectroscopy.py` | `_three_magnon_spatial_evidence` | Kontrola geometrii i fazy zmierzonego pola | Postprocessing |
| `packages/fullmag-py/src/fullmag/analysis/nonlinear_spectroscopy.py` | `_primitive_translation_coverage` | Kontrola generowania pełnej sieci translacji | Postprocessing |
| `packages/fullmag-py/src/fullmag/analysis/nonlinear_spectroscopy.py` | `_bloch_pair_error` | Kontrola faz translacji profilu i pola | Postprocessing |
| `packages/fullmag-py/src/fullmag/analysis/nonlinear_spectroscopy.py` | `compute_three_magnon_bicoherence` | Estymator bikoherencji trójmagnonowej 3MS $b^2(f_1, f_2)$ ze strażnikiem wspólnego napędu | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/pptx_report.py` | `export_topological_excitation_pptx` | Bez-zależnościowy generator prezentacji ECMA-376 OOXML `.pptx` 16:9 | Zaimplementowane |
| `crates/fullmag-api/src/router_v2/handlers/analysis/magnetic_textures.rs` | `submit_texture_analysis_job` | Endpoint OpenAPI v2 asynchronicznych zadań analizy tekstur (`202 Accepted`) | Zaimplementowane |
| `crates/fullmag-api/src/router_v2/handlers/analysis/magnetic_textures.rs` | `export_topological_pptx_report` | Endpoint OpenAPI v2 atomowej generacji i weryfikacji raportu `.pptx` | Zaimplementowane |
| `apps/control-room/src/shared/domain/analysis/topologicalModes.ts` | `function classifyTopologicalModeSlice` | Interaktywna projekcja biegunowa $(r, \varphi)$ i klasyfikacja harmonicznych w Control Room | Zaimplementowane |
| `apps/control-room/src/modules/analysis-magnetic-textures/MagneticTexturesPlugin.tsx` | `magneticTexturesPlugin` | Ósmy moduł core `analysis.magnetic-textures` (`order: 58`) w `Analyze Studio` | Zaimplementowane |
