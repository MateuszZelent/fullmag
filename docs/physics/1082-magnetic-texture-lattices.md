# 1082 — Sieci skyrmionów, macierze vorteksów, defekty topologiczne sieci i dynamika kolektywna

- **Status:** planowany kontrakt fizyczny i analityczny w trakcie wdrożenia (`implemented_partial` dla generatorów stanów początkowych sieci oraz prymitywów orbit i FFT)
- **Data:** 2026-12-25
- **Właściciel kontraktu:** Fullmag core physics / Analyze Studio
- **Powiązane noty fizyczne:** [0940 — Ładunek topologiczny](0940-topological-charge-observable.md), [1040 — Obserwable MTJ i diagnostyka vorteksów](1040-mtj-electrical-observables-spin-diode-and-vortex-diagnostics.md), [1080 — Spektroskopia wzbudzeń tekstur topologicznych](1080-topological-spin-texture-excitation-spectroscopy.md), [1081 — Detekcja i śledzenie tekstur magnetycznych](1081-magnetic-texture-detection-and-tracking.md), [1083 — Transport i rozpraszanie w falowodach](1083-waveguide-texture-transport-and-scattering.md)
- **Powiązane specyfikacje:** [Plan implementacji Magnetic Textures](../superpowers/plans/2026-12-25-magnetic-textures-plan.md), [35 — Magnetic Textures, API v2 i eksport PPTX](../specs/frontend-v2/35-topological-excitation-analysis-and-pptx-export.md)

(problem-statement)=
## 1. Domena fizyczna i cel analizy

W kryształach chiralnych (np. MnSi, FeGe, wielowarstwach Pt/Co/Ir), układach z oddziaływaniem dipolowym oraz litograficznych macierzach nanodysków magnetycznych tekstury topologiczne tworzą uporządkowane struktury wielociałowe: heksagonalne i kwadratowe sieci skyrmionów (*skyrmion crystals*, SkX), jednowymiarowe łańcuchy w nanokanałach oraz sprzężone macierze oscylatorów vorteksowych. Sama inicjalizacja stanu początkowego (`fm.init.texture.skyrmion_lattice`) nie stanowi dowodu równowagi krystalicznej ani uporządkowania po relaksacji lub pod wpływem prądu i temperatury.

Rygorystyczna analiza takich układów wymaga jednoczesnego rozwiązania czterech problemów:

1. **Geometrii sąsiedztwa z uwzględnieniem szwów PBC i brzegów próbki:** wyznaczenia grafu Voronoia–Delaunaya bez zaliczania niekompletnych komórek brzegowych do defektów objętościowych i bez wybierania arbitralnej przekątnej kwadratu jako pierwszego sąsiada.
2. **Rozróżnienia porządku lokalnego od koherencji domenowej:** oddzielenia modułu globalnej średniej fazowej $\Psi_{n,\mathrm{coh}} = \lvert\langle \psi_n \rangle\rvert$ (wrażliwego na granice ziaren orientacyjnych) od średniej modułów lokalnych $\Psi_{n,\mathrm{loc}} = \langle\lvert \psi_n \rvert\rangle$ dla symetrii sześciokrotnej ($n = 6$) i czterokrotnej ($n = 4$), wraz z identyfikacją dyslokacji jako par dysklinacji 5–7 i wektora Burgersa.
3. **Separacji ruchu ciała sztywnego i odkształcenia afinicznego od fluktuacji wewnętrznych:** sztywna translacja całej sieci skyrmionów pod wpływem prądu nie może generować pozornego wzrostu wewnętrznego średniego przemieszczenia kwadratowego (MSD), a w macierzy osobnych nanodysków trzeba rozdzielić stałe środki geometryczne dysków $\mathbf{R}_{\mathrm{disk},j}$ od dynamicznych wychyleń rdzeni $\boldsymbol{\xi}_j(t)$.
4. **Spektroskopii modów kolektywnych:** rozdzielenia podłużnych i poprzecznych fononów sieci tekstur, kolektywnych modów oddychających oraz synchronizacji fazowej oscylatorów vorteksowych.

---

(governing-equations)=
## 2. Równania rządzące i definicje obserwabli

### 2.1. Parametry porządku orientacyjnego wiązań $\psi_n$, ładunek dysklinacji i porządek łańcucha 1D

Dla zbioru $N$ środków rdzeni $\{\mathbf{R}_i\}$ wyznaczonych zgodnie z notą `1081` budujemy graf sąsiedztwa pierwszej powłoki (z triangulacji Delaunaya z obrazami okresowymi PBC dla sieci trójkątnej $n = 6$ oraz z symetrycznego odcięcia powłoki radialnej wykluczającego przekątne $\sqrt{2}\bar{a}$ dla sieci kwadratowej $n = 4$). Dla każdego wewnętrznego rdzenia $i$ ($i = 1, \dots, N_{\mathrm{int}}$, z wyłączeniem komórek przecinających otwarty brzeg próbki) o $N_{\mathrm{nb},i}$ sąsiadach pod kątami wiązań $\theta_{ij}$ definiujemy zespolony parametr Halperina–Nelsona $\psi_n(i)$, globalną koherencję orientacyjną $\Psi_{n,\mathrm{coh}}$, średnie uporządkowanie lokalne $\Psi_{n,\mathrm{loc}}$, ładunek dysklinacji sześciokrotnej $\delta z_i$ oraz znormalizowane odchylenie odstępów $\Delta s_l$ dla jednowymiarowego łańcucha o $N_{\mathrm{ch}}$ rdzeniach i średnim kroku $\bar{a}_{\mathrm{ch}}$:

```{math}
:label: eq-1082-bond-orientational-order-and-chain
\psi_n(i) = \frac{1}{N_{\mathrm{nb},i}}\sum_{j=1}^{N_{\mathrm{nb},i}} \mathrm{e}^{\mathrm{i} n \theta_{ij}},
\qquad
\Psi_{n,\mathrm{coh}} = \left\lvert \frac{1}{N_{\mathrm{int}}}\sum_{i=1}^{N_{\mathrm{int}}} \psi_n(i)\right\rvert,
\qquad
\Psi_{n,\mathrm{loc}} = \frac{1}{N_{\mathrm{int}}}\sum_{i=1}^{N_{\mathrm{int}}} \left\lvert \psi_n(i)\right\rvert,
\qquad
\delta z_i = N_{\mathrm{nb},i} - 6,
\qquad
\sigma_{\mathrm{ch}} = \frac{1}{\bar{a}_{\mathrm{ch}}}\sqrt{\frac{1}{N_{\mathrm{ch}}-1}\sum_{l=1}^{N_{\mathrm{ch}}-1}\left(\Delta s_l - \bar{a}_{\mathrm{ch}}\right)^2}.
```

Obrót sztywny całej sieci o kąt $\alpha_{\mathrm{rot}}$ mnoży $\psi_n(i)$ przez czynnik fazowy $\mathrm{e}^{\mathrm{i} n \alpha_{\mathrm{rot}}}$, pozostawiając moduły $\lvert\psi_n(i)\rvert$, $\Psi_{n,\mathrm{coh}}$ i $\Psi_{n,\mathrm{loc}}$ ściśle niezmienniczymi. W polikrystalicznej sieci wielodomenowej $\Psi_{6,\mathrm{loc}} \approx 1$, podczas gdy $\Psi_{6,\mathrm{coh}} \ll 1$.

### 2.2. Funkcja korelacji par $g(r)$, statyczny czynnik struktury $S_R(\mathbf{k})$ i wektor Burgersa

Rozkład odległości minimalnego obrazu $\mathbf{R}_{ij}^{\mathrm{min}}$ charakteryzuje radialna funkcja korelacji par $g(r)$ z jawną normalizacją faktycznie dostępną powierzchnią pierścienia $A_{\mathrm{ring},i}(r, \Delta r)$ wewnątrz domeny o polu $A_{\mathrm{dom}}$ (eliminującą sztuczny spadek $g(r)$ przy otwartych granicach próbki) oraz statyczny czynnik struktury centrów $S_R(\mathbf{k})$. Dla izolowanej dyslokacji sieci heksagonalnej (związanej pary dysklinacji 5–7 o $\delta z = -1$ i $\delta z = +1$) obwód Burgersa $\mathcal{C}_{\mathrm{B}}$ po zorientowanych krawędziach sieci odniesienia wyznacza topologiczny wektor Burgersa $\mathbf{b}_{\mathrm{B}}$:

```{math}
:label: eq-1082-pair-correlation-and-structure-factor
g(r) = \frac{A_{\mathrm{dom}}}{N(N-1)}\sum_{i=1}^{N}\sum_{j \neq i} \frac{K_{\Delta r}\!\left(\left\lVert \mathbf{R}_{ij}^{\mathrm{min}}\right\rVert - r\right)}{A_{\mathrm{ring},i}(r, \Delta r)},
\qquad
S_R(\mathbf{k}) = \frac{1}{N}\left\lvert \sum_{j=1}^{N} \mathrm{e}^{-\mathrm{i}\mathbf{k}\cdot\mathbf{R}_j}\right\rvert^2,
\qquad
\mathbf{b}_{\mathrm{B}} = \sum_{e \in \mathcal{C}_{\mathrm{B}}} \Delta\mathbf{R}_e^{\mathrm{ref}}.
```

Wakey (luki obsadzenia w znanej sieci odniesienia) są odróżniane od niepewnej detekcji (`under_resolved` / `ambiguous`) poprzez porównanie lokalnej gęstości ładunku Berga–Lüschera w pustym węźle z tłem ferromagnetycznym.

### 2.3. Dekompozycja dryfu, obrotu i odkształcenia afinicznego oraz wychylenia w macierzy dysków

Dla wspólnego zbioru zidentyfikowanych trajektorii względem położeń odniesienia $\mathbf{R}_{j,0}$ (ze środkiem ciężkości $\bar{\mathbf{R}}_0$) rozkładamy całkowite przemieszczenie rozwinięte $\mathbf{u}_j(t)$ metodą najmniejszych kwadratów na średni dryf populacji $\mathbf{u}_{\mathrm{drift}}(t)$, jednorodny gradient deformacji afinicznej $\mathbf{F}_{\mathrm{aff}}(t)$ (z którego wydzielamy liniowy symetryczny tensor odkształcenia sieci $\boldsymbol{\varepsilon}_{\mathrm{lat}}$ i obrót sztywny) oraz nieafiniczne przemieszczenie resztkowe $\tilde{\mathbf{u}}_j(t)$. Dla litograficznej macierzy osobnych nanodysków o środkach geometrycznych $\mathbf{R}_{\mathrm{disk},j}$ lokalną zmienną dynamiczną każdego oscylatora jest wektor wychylenia rdzenia $\boldsymbol{\xi}_j(t)$:

```{math}
:label: eq-1082-affine-strain-and-vortex-array-displacement
\mathbf{u}_j(t) = \mathbf{R}_j^{\mathrm{unw}}(t) - \mathbf{R}_{j,0} = \mathbf{u}_{\mathrm{drift}}(t) + \left(\mathbf{F}_{\mathrm{aff}}(t) - \mathbf{I}_2\right)\left(\mathbf{R}_{j,0} - \bar{\mathbf{R}}_0\right) + \tilde{\mathbf{u}}_j(t),
\qquad
\boldsymbol{\varepsilon}_{\mathrm{lat}} = \frac{1}{2}\left(\mathbf{F}_{\mathrm{aff}} + \mathbf{F}_{\mathrm{aff}}^{\mathsf{T}}\right) - \mathbf{I}_2,
\qquad
\boldsymbol{\xi}_j(t) = \mathbf{R}_j(t) - \mathbf{R}_{\mathrm{disk},j}.
```

Zarówno sygnał w układzie laboratoryjnym $\mathbf{u}_j(t)$, jak i sygnał współporuszający się $\tilde{\mathbf{u}}_j(t)$ są zachowywane równolegle, tak aby odjęcie dryfu nie wyzerowało badanego jednorodnego modu translacyjnego $\mathbf{q} = \mathbf{0}$ całej sieci (np. modów obrotowych SkX wzbudzanych jednorodnym polem RF, Mochizuki 2012).

Dopasowanie odkształcenia odnosi położenia do wspólnej konfiguracji odniesienia. W okresowej komórce skośnej stosowany jest najbliższy obraz euklidesowy względem tej konfiguracji. Przy dużych przemieszczeniach względem odniesienia wybór obrazu może być niejednoznaczny. W łańcuchu periodycznym odstępy obejmują również parę łączącą ostatni węzeł z pierwszym obrazem. Dla jednego kierunku okresowego odległość obrazu jest wyznaczana przez rzut na wektor okresu.

W analizie serii dryf populacji jest modułem prędkości centroidu z dopasowania liniowego w zapisanym oknie. Wymaga pełnych, ciągłych śladów o zgodnym zegarze fizycznym i stałym składzie populacji. To estymata dla okna, bez kwalifikacji ruchu ustalonego. Porównanie wymaga zgodnego okna czasu, geometrii oraz liczebności według obiektu i klasy tekstury. Identyfikatory rdzeni obowiązują lokalnie dla biegu.

### 2.4. Średnie przemieszczenie kwadratowe (MSD) i bramka kwalifikacji dyfuzji

W układzie współporuszającym się (po odjęciu dryfu populacji) średnie przemieszczenie kwadratowe $\mathrm{MSD}_{\mathrm{com}}(\tau)$ dla opóźnienia czasowego $\tau$ obliczamy po parach próbek $N_{\mathrm{val}}(\tau)$ należących do nieprzerwanych segmentów `track_id`. Efektywny współczynnik dyfuzji $D_{\mathrm{eff}}$ w wymiarze $d_{\mathrm{eff}} \in \{1, 2\}$ jest wyznaczany z nachylenia liniowego reżimu dyfuzyjnego:

```{math}
:label: eq-1082-msd-and-diffusion-gate
\mathrm{MSD}_{\mathrm{com}}(\tau) = \frac{1}{N_{\mathrm{val}}(\tau)}\sum_{j=1}^{N_{\mathrm{val}}(\tau)} \left\lVert \tilde{\mathbf{u}}_j(t_0 + \tau) - \tilde{\mathbf{u}}_j(t_0)\right\rVert^2,
\qquad
D_{\mathrm{eff}} = \frac{1}{2 d_{\mathrm{eff}}}\frac{\mathrm{d}\,\mathrm{MSD}_{\mathrm{com}}(\tau)}{\mathrm{d}\tau}.
```

Dla sztywnej translacji bez deformacji zachodzi dokładnie $\tilde{\mathbf{u}}_j(t) \equiv \mathbf{0}$ oraz $\mathrm{MSD}_{\mathrm{com}}(\tau) \equiv 0$. Wartość $D_{\mathrm{eff}}$ jest publikowana wyłącznie wtedy, gdy szereg spełnia bramkę liniowości ($\lvert\alpha_{\mathrm{log}} - 1\rvert \le 0.15$ dla $\mathrm{MSD}_{\mathrm{com}} \propto \tau^{\alpha_{\mathrm{log}}}$) na co najmniej kilkudziesięciu niezależnych oknach czasowych; pojedyncza klatka ani pojedyncza wartość $\Psi_{6,\mathrm{coh}}$ nigdy nie służą do deklarowania termodynamicznej fazy heksatycznej lub cieczowej.

### 2.5. Kolektywne widma fononowe sieci i parametr synchronizacji fazowej Kuramoto

Dla $N_{\mathrm{com}}$ wspólnie śledzonych rdzeni na równomiernej siatce czasu $t_n$ ($n = 0, \dots, N_t - 1$) rzutujemy przemieszczenia $\tilde{\mathbf{u}}_j(t_n)$ na wersory polaryzacji podłużnej i poprzecznej $\hat{\mathbf{e}}_\lambda(\mathbf{q})$ ($\lambda \in \{\parallel, \perp\}$ względem wektora falowego $\mathbf{q}$) i wyznaczamy zespoloną amplitudę kolektywną $\tilde{u}_\lambda(\mathbf{q}, \omega)$ (analogicznie dla fluktuacji promieni $\delta r_{\mathrm{eq},j}$ i gęstości centrów). Dla macierzy auto-oscylatorów vorteksowych lub sprzężonych orbit żyroskopowych o chwilowych fazach $\Phi_j(t)$ stopień synchronizacji mierzy parametr porządku Kuramoto $r_{\mathrm{sync}}(t) \in [0, 1]$:

```{math}
:label: eq-1082-collective-phonon-and-phase-spectra
\tilde{u}_\lambda(\mathbf{q}, \omega) = \frac{1}{\sqrt{N_{\mathrm{com}} N_t}}\sum_{j=1}^{N_{\mathrm{com}}}\sum_{n=0}^{N_t - 1} \left(\hat{\mathbf{e}}_\lambda(\mathbf{q})\cdot\tilde{\mathbf{u}}_j(t_n)\right)\mathrm{e}^{-\mathrm{i}(\mathbf{q}\cdot\mathbf{R}_{j,0} - \omega t_n)},
\qquad
r_{\mathrm{sync}}(t) = \frac{1}{N_{\mathrm{com}}}\left\lvert \sum_{j=1}^{N_{\mathrm{com}}} \mathrm{e}^{\mathrm{i}\Phi_j(t)}\right\rvert.
```

Kanał wektorowych fluktuacji magnetyzacji zachowuje osobne składowe podczas transformacji i rekonstrukcji amplitudy. Rekonstrukcja sygnału skalarnego zwraca jedną wartość na węzeł, a sygnału wektorowego trzy składowe. Suma mocy składowych służy do prezentacji widma i nie zastępuje amplitud potrzebnych do rekonstrukcji.

Kwalifikacja widma jako dyspersji kryształu wymaga jawnych wektorów prymitywnych, periodycznego kierunku źródła, pełnego obsadzenia komórek i zgodności wektorów falowych z komórką symulacji. Po odjęciu wspólnej translacji średnie położenia muszą zgadzać się z siecią z tolerancją względną $10^{-3}$, a maksymalne wychylenie w oknie nie może przekraczać $0{,}1$ długości najkrótszego badanego wektora sieci. Ta bramka obejmuje jednowymiarowy łańcuch i dwuwymiarową sieć Bravaisa z jednym rdzeniem na komórkę. Brak dowodu pozostawia widmo odpowiedzi skończonej. Bramka nie rozstrzyga fazy termodynamicznej.

Zmiana magnetyzacji $\delta\mathbf{m}$ jest różnicą jednostkowych kierunków pola i pola odniesienia w tych samych punktach przestrzeni. Średnia dla stałego ROI lub ruchomego dysku rdzenia używa wag pól komórek FDM albo lumpowanych wag pola trójkątów FEM P1. Granica ROI lub dysku jest przybliżona przez kwadraturę. Pomiar odrzuca okno o pokryciu poza przedziałem $[0{,}8,1{,}2]$ pola nominalnego oraz próbki o niewystarczającej rozdzielczości. Odniesienie pochodzi z pierwszej klatki lub z osobnego, jednoklatkowego źródła o zgodnej geometrii. Jawna tablica wejściowa pozostaje niezweryfikowana pod względem pochodzenia.

W układach periodycznych wektory $\mathbf{q}$ leżą na dyskretnej siatce odwrotnej strefy Brillouina kryształu tekstur; w układach skończonych bez PBC gęstość widmowa $\lvert\tilde{u}_\lambda(\mathbf{q}, \omega)\rvert^2$ jest oznaczana jawnie jako skończone widmo odpowiedzi przestrzennej.

---

(symbols-and-si-units)=
## 3. Tabela symboli i jednostek SI

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $\psi_n$ | Lokalny zespolony parametr porządku orientacyjnego wiązań rzędu $n$ | $1$ |
| $i$ | Indeks analizowanego rdzenia tekstury w sieci | $1$ |
| $N_{\mathrm{nb},i}$ | Liczba sąsiadów pierwszej powłoki dla wewnętrznego rdzenia $i$ | $1$ |
| $j$ | Indeks sąsiedniego lub sumowanego rdzenia w populacji | $1$ |
| $n$ | Rząd krotności symetrii orientacyjnej ($n = 4$ lub $n = 6$) | $1$ |
| $\theta_{ij}$ | Kąt wiązania od rdzenia $i$ do sąsiada $j$ w płaszczyźnie przekroju | $\mathrm{rad}$ |
| $\Psi_{n,\mathrm{coh}}$ | Moduł globalnej koherentnej średniej parametru orientacyjnego $\psi_n$ | $1$ |
| $N_{\mathrm{int}}$ | Liczba wewnętrznych rdzeni z wyłączeniem komórek brzegowych | $1$ |
| $\Psi_{n,\mathrm{loc}}$ | Średnia arytmetyczna lokalnych modułów $\lvert\psi_n(i)\rvert$ | $1$ |
| $\delta z_i$ | Topologiczny ładunek dysklinacji względem koordynacji sześciokrotnej | $1$ |
| $\sigma_{\mathrm{ch}}$ | Względne odchylenie standardowe odstępów w łańcuchu jednowymiarowym | $1$ |
| $\bar{a}_{\mathrm{ch}}$ | Średni odstęp pomiędzy kolejnymi rdzeniami w łańcuchu 1D | $\mathrm{m}$ |
| $N_{\mathrm{ch}}$ | Liczba uporządkowanych rdzeni w łańcuchu jednowymiarowym | $1$ |
| $l$ | Indeks kolejnego wiązania wzdłuż osi łańcucha 1D | $1$ |
| $\Delta s_l$ | Odległość pomiędzy sąsiednimi rdzeniami $l$ i $l+1$ w łańcuchu | $\mathrm{m}$ |
| $g$ | Radialna funkcja korelacji par środków tekstur | $1$ |
| $r$ | Odległość radialna w funkcji korelacji par | $\mathrm{m}$ |
| $A_{\mathrm{dom}}$ | Efektywne pole powierzchni domeny analizy sieci | $\mathrm{m^2}$ |
| $N$ | Całkowita liczba wykrytych rdzeni w analizowanej klatce | $1$ |
| $K_{\Delta r}$ | Funkcja indykatorowa przedziału radialnego o szerokości $\Delta r$ | $1$ |
| $\mathbf{R}_{ij}^{\mathrm{min}}$ | Wektor separacji pary $(i, j)$ w konwencji minimalnego obrazu PBC | $\mathrm{m}$ |
| $A_{\mathrm{ring},i}$ | Pole części pierścienia $(r, \Delta r)$ wokół $i$ zawartej w domenie | $\mathrm{m^2}$ |
| $\Delta r$ | Szerokość przedziału histogramu radialnego $g(r)$ | $\mathrm{m}$ |
| $S_R$ | Statyczny czynnik struktury położeń środków rdzeni | $1$ |
| $\mathbf{k}$ | Dwuwymiarowy wektor falowy w przestrzeni odwrotnej przekroju | $\mathrm{rad\,m^{-1}}$ |
| $\mathbf{R}_j$ | Położenie środka $j$-tego rdzenia w płaszczyźnie przekroju | $\mathrm{m}$ |
| $\mathbf{b}_{\mathrm{B}}$ | Wektor Burgersa dyslokacji sieci tekstur | $\mathrm{m}$ |
| $e$ | Skierowana krawędź na zamkniętym obwodzie Burgersa | $1$ |
| $\mathcal{C}_{\mathrm{B}}$ | Zamknięty obwód Delaunaya otaczający rdzeń dyslokacji 5–7 | $1$ |
| $\Delta\mathbf{R}_e^{\mathrm{ref}}$ | Wektor kroku sieci idealnej odpowiadający krawędzi $e$ obwodu | $\mathrm{m}$ |
| $\mathbf{u}_j$ | Całkowite rozwinięte przemieszczenie rdzenia $j$ od stanu odniesienia | $\mathrm{m}$ |
| $t$ | Czas fizyczny próbki dynamicznej | $\mathrm{s}$ |
| $\mathbf{R}_j^{\mathrm{unw}}$ | Rozwinięte położenie rdzenia $j$ po uwzględnieniu szwów PBC | $\mathrm{m}$ |
| $\mathbf{R}_{j,0}$ | Położenie odniesienia rdzenia $j$ w konfiguracji referencyjnej | $\mathrm{m}$ |
| $\mathbf{u}_{\mathrm{drift}}$ | Średni wektor dryfu translacyjnego całej populacji rdzeni | $\mathrm{m}$ |
| $\mathbf{F}_{\mathrm{aff}}$ | Dwuwymiarowa macierz dopasowanego gradientu deformacji afinicznej | $1$ |
| $\mathbf{I}_2$ | Jednostkowa macierz wymiaru $2\times 2$ | $1$ |
| $\bar{\mathbf{R}}_0$ | Środek geometryczny konfiguracji odniesienia populacji | $\mathrm{m}$ |
| $\tilde{\mathbf{u}}_j$ | Nieafiniczne (współporuszające się) przemieszczenie resztkowe rdzenia $j$ | $\mathrm{m}$ |
| $\boldsymbol{\varepsilon}_{\mathrm{lat}}$ | Symetryczny liniowy tensor odkształcenia sieci tekstur | $1$ |
| $\boldsymbol{\xi}_j$ | Wektor wychylenia rdzenia vorteksu względem środka nanodysku $j$ | $\mathrm{m}$ |
| $\mathbf{R}_{\mathrm{disk},j}$ | Stały geometryczny środek $j$-tego nanodysku w macierzy | $\mathrm{m}$ |
| $\mathrm{MSD}_{\mathrm{com}}$ | Średnie przemieszczenie kwadratowe w układzie współporuszającym się | $\mathrm{m^2}$ |
| $\tau$ | Opóźnienie czasowe w estymatorze autokorelacji i MSD | $\mathrm{s}$ |
| $N_{\mathrm{val}}$ | Liczba ważnych par próbek ciągłych dla opóźnienia $\tau$ | $1$ |
| $t_0$ | Chwila początkowa okna opóźnienia w estymatorze MSD | $\mathrm{s}$ |
| $D_{\mathrm{eff}}$ | Efektywny współczynnik dyfuzji translacyjnej tekstur | $\mathrm{m^2\,s^{-1}}$ |
| $d_{\mathrm{eff}}$ | Efektywny wymiar swobodnego ruchu dyfuzyjnego ($1$ lub $2$) | $1$ |
| $\tilde{u}_\lambda$ | Zespolona amplituda Fouriera kolektywnego modu przemieszczeń sieci | $\mathrm{m}$ |
| $\mathbf{q}$ | Wektor falowy kolektywnego wzbudzenia fononowego sieci | $\mathrm{rad\,m^{-1}}$ |
| $\omega$ | Częstotliwość kątowa wzbudzenia kolektywnego | $\mathrm{rad\,s^{-1}}$ |
| $N_{\mathrm{com}}$ | Liczba rdzeni o ciągłej tożsamości we wspólnym oknie widmowym | $1$ |
| $N_t$ | Liczba równomiernych próbek czasowych w oknie widmowym | $1$ |
| $n_t$ | Dyskretny indeks próbki czasowej w transformacie Fouriera | $1$ |
| $\hat{\mathbf{e}}_\lambda$ | Wersor polaryzacji podłużnej lub poprzecznej modu sieci | $1$ |
| $t_n$ | Czas fizyczny $n$-tej równomiernej próbki w oknie widmowym | $\mathrm{s}$ |
| $r_{\mathrm{sync}}$ | Parametr synchronizacji fazowej Kuramoto populacji oscylatorów | $1$ |
| $\Phi_j$ | Chwilowa faza oscylacji lub orbity żyroskopowej $j$-tego rdzenia | $\mathrm{rad}$ |

*(Uwaga oznaczeniowa: w równaniu {eq}`eq-1082-collective-phonon-and-phase-spectra` wskaźnik sumowania po próbkach czasowych $n = 0, \dots, N_t - 1$ odpowiada czasom $t_n$, spójnie z symbolem dyskretnego kroku $n_t$.)*

---

(assumptions-and-validity)=
## 4. Założenia i granice ważności

1. **Wyłączenie komórek brzegowych z liczenia defektów:** w próbkach otwartych (bez PBC) komórki Voronoia przecinające granicę maski materiału lub których otoczka Delaunaya dotyka brzegu są oznaczane jako `boundary_cell = True` i bezwzględnie wyłączane ze statystyki dysklinacji $\delta z_i$ oraz $\Psi_{n,\mathrm{coh}} / \Psi_{n,\mathrm{loc}}$.
2. **Kryterium pierwszej powłoki dla sieci kwadratowej ($n = 4$):** czysta triangulacja Delaunaya zdegenerowanego kwadratu dodaje arbitralną przekątną o długości $\sqrt{2}a_0$, zaburzając liczbę koordynacyjną do $5$ lub $6$. Dlatego dla symetrii `square` (lub trybu porównawczego `auto`) pierwsza powłoka filtruje krawędzie Delaunaya progiem radialnym $r_{ij} \le \eta_{\mathrm{sq}}\tilde{a}_1$ ($\eta_{\mathrm{sq}} = 1.22 < \sqrt{2}$), zachowując dokładnie czterech fizycznych sąsiadów.
3. **Ciągłość tożsamości w widmach kolektywnych:** transformata $\tilde{u}_\lambda(\mathbf{q}, \omega)$ jest obliczana wyłącznie na podzbiorze $N_{\mathrm{com}}$ rdzeni zachowujących ciągły `segment_id` w wybranym oknie czasowym o stałym kroku $\Delta t_s$ (jitter $\le 10^{-6}\Delta t_s$). Utrata pojedynczego ID jest jawnie raportowana przez stosunek pokrycia $N_{\mathrm{com}} / N_{\max}$.
4. **Rozdzielenie składników bimeronu:** sparowane pół-rdzenie pojedynczego bimeronu (`1081`) są reprezentowane w analizie sieci przez jeden środek ciężkości obiektu złożonego, aby nie podwajać sztucznie gęstości węzłów sieci.

---

(python-api)=
## 5. Publiczne API Python i przykład przepływu `# %%`

Inicjalizacja sieci korzysta z `fm.init.texture.skyrmion_lattice(...)`, monitor `study.monitors.add_textures(..., texture_family="lattice")` rejestruje trajektorie wszystkich rdzeni, a funkcje `fm.analysis.analyze_lattice` wyznaczają strukturę, defekty i widma kolektywne.

### 5.1. Wykonywalny wzorzec przepływu (`# %%`)

```python
# %% 1. Konfiguracja kryształu skyrmionów z warunkami periodycznymi PBC w X i Y
import fullmag as fm

study = fm.study("skyrmion_crystal_lattice_and_collective_modes")
study.engine("fdm")
study.device("auto", precision="double")
study.mode("strict")
study.cell(2.0e-9, 2.0e-9, 2.0e-9)
study.pbc(x=True, y=True, z=False)

film = study.geometry(
    fm.Box(size=(240e-9, 208e-9, 2e-9), name="chiral_film"),
    name="chiral_film",
    object_id="chiral_film",
)
film.Ms = 3.84e5
film.Aex = 3.25e-12
film.Dbulk = 0.583e-3
film.alpha = 0.01
film.m = fm.init.texture.skyrmion_lattice(
    lattice_constant=60e-9,
    radius=16e-9,
    wall_width=6e-9,
    lattice="hexagonal",
    kind="bloch",
    chirality=1,
    core_polarity=-1,
)

study.disable_demag()
study.b_ext(0.0, 0.0, 0.18)

# %% 2. Relaksacja sieci i pobudzenie słabym impulsem pola do widma kolektywnego
study.stages.add_relax(
    stage_id="relax_skx",
    algorithm="projected_gradient_bb",
    max_steps=30_000,
    tolT=1e-6,
)
study.stages.add_run(
    stage_id="collective_ringdown",
    until=4.0e-9,
)

# %% 3. Kontrakt analizy struktury sieci, defektów 5-7 i widm kolektywnych
lattice_analysis_spec = {
    "symmetry": "hexagonal",
    "square_shell_cutoff_ratio": 1.22,
    "exclude_boundary_cells": True,
    "gr_bin_width_m": 2.0e-9,
    "gr_max_radius_m": 120.0e-9,
    "remove_motion": "affine",
    "compute_msd": True,
}
```

### 5.2. Wyczerpująca tabela parametrów publicznego API

(contract-1082-voronoi-orientational-order)=
(contract-1082-disclination-defects-and-burgers)=
(contract-1082-affine-drift-and-collective-spectra)=

| Parametr | Typ | Domyślny | Jednostka SI | Walidacja | Znaczenie | Wsparcie backendów | Destynacja `ProblemIR` |
|---|---|---|---|---|---|---|---|
| `skyrmion_lattice.lattice_constant` | `float` | `required` | $\mathrm{m}$ | `lattice_constant > 2 * radius` | Stała sieci stanu początkowego kryształu skyrmionów | FDM/FEM CPU/GPU | `objects[].initial_magnetization.preset.params.lattice_constant` |
| `skyrmion_lattice.lattice` | `str` | `"hexagonal"` | $1$ | `"hexagonal"` lub `"square"` | Typ symetrii sieci początkowej (trójkątna lub kwadratowa) | FDM/FEM CPU/GPU | `objects[].initial_magnetization.preset.params.lattice` |
| `LatticeAnalysisConfig.symmetry` | `str` | `"auto"` | $1$ | `"auto"`, `"hexagonal"`, `"square"` lub `"chain_1d"` | Wybór symetrii odniesienia dla pierwszej powłoki i parametrów $\psi_n$ | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.textures.lattice.symmetry` |
| `LatticeAnalysisConfig.square_shell_cutoff_ratio` | `float` | `1.22` | $1$ | `1.05 <= square_shell_cutoff_ratio < 1.40` | Względny próg odcięcia przekątnych $\sqrt{2}a_0$ w pierwszej powłoce kwadratu | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.textures.lattice.square_shell_cutoff_ratio` |
| `LatticeAnalysisConfig.exclude_boundary_cells` | `bool` | `True` | $1$ | Wartość logiczna `bool` | Wyłączenie komórek brzegowych z klasyfikacji dysklinacji i średnich $\Psi_n$ | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.textures.lattice.exclude_boundary_cells` |
| `LatticeAnalysisConfig.gr_bin_width_m` | `float` | `2.0e-9` | $\mathrm{m}$ | `gr_bin_width_m > 0.0` | Szerokość przedziału radialnego $\Delta r$ w estymatorze korelacji par $g(r)$ | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.textures.lattice.gr_bin_width_m` |
| `CollectiveAnalysisConfig.remove_motion` | `str` | `"affine"` | $1$ | `"none"`, `"drift"`, `"rigid"` lub `"affine"` | Metoda wydzielania ruchu populacji przed wyznaczeniem $\tilde{\mathbf{u}}_j(t)$ i MSD | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.textures.collective.remove_motion` |
| `CollectiveAnalysisConfig.msd_min_independent_windows` | `int` | `16` | $1$ | `msd_min_independent_windows >= 8` | Minimalna liczba niezależnych okien wymagana do publikacji dyfuzji $D_{\mathrm{eff}}$ | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.textures.collective.msd_min_independent_windows` |

---

(problem-ir)=
## 6. Mapowanie do `ProblemIR` i provenance

Parametry stanu początkowego `fm.init.texture.skyrmion_lattice` trafiają do istniejącego `PresetTexture` w `ProblemIR`, monitor próbkowania `texture_family="lattice"` używa `OutputIR::TextureMonitor` z noty `1081`, natomiast obliczenia strukturalne Voronoia/Delaunaya, korelacji $g(r)$, czynnika struktury $S_R(\mathbf{k})$ i widm kolektywnych są czystym postprocessingiem zapisywanym w artefakcie `fullmag.magnetic_textures.v1`.

| Element Python | Destynacja `ProblemIR` / artefaktu | Normalizacja i provenance |
|---|---|---|
| `skyrmion_lattice.lattice_constant` | `objects[].initial_magnetization.preset.params.lattice_constant` | Dodatnia stała sieci w metrach SI, walidowana wobec $2 R$ |
| `skyrmion_lattice.lattice` | `objects[].initial_magnetization.preset.params.lattice` | `"hexagonal"` lub `"square"` (`preset_version = 2`) |
| `TextureMonitor(texture_family="lattice", ...)` | `study.sampling.outputs[].texture_monitor` | Zapis okresu `every_s`, polityki zapisu i urządzenia analizy |
| `LatticeAnalysisConfig.*`, `CollectiveAnalysisConfig.*` | `postprocess_only:analysis.textures.{lattice,collective}.*` | Zapis kryterium pierwszej powłoki, wektorów PBC, konfiguracji odniesienia i stosunku pokrycia $N_{\mathrm{com}}/N_{\max}$ |

---

(round-trip-and-failure-semantics)=
## 7. Semantyka round-trip, `Requested intent`, `Resolved execution` i błędy

- **Requested intent:** konfiguracja zachowuje wybraną symetrię (`"auto"`, `"hexagonal"`, `"square"`, `"chain_1d"`), żądaną metodę usuwania ruchu (`"none"`, `"drift"`, `"rigid"`, `"affine"`), wektory siatki odwrotnej $\mathbf{q}$ oraz listę `object_id` w przypadku macierzy wielu osobnych nanodysków.
- **Resolved execution:** wynik `LatticeResult` zapisuje faktyczną liczbę wykrytych rdzeni $N$, liczbę rdzeni wewnętrznych $N_{\mathrm{int}}$ po odrzuceniu brzegu, rozwiązaną stałą sieci $\bar{a}$ po relaksacji, użyte wektory okresów PBC, liczbę ciągłych trajektorii $N_{\mathrm{com}}$ w widmie kolektywnym, tor źródłowego solvera (`fdm_cpu` / `fdm_gpu` / `fem_cpu` / `fem_gpu`) oraz urządzenie analizy (`cpu`).
- **Validation errors:** mniej niż 3 niewspółliniowe rdzenie przy żądaniu triangulacji Delaunaya 2D (lub mniej niż 2 rdzenie dla łańcucha 1D), `gr_bin_width_m <= 0`, `square_shell_cutoff_ratio >= 1.40` (obejmujące przekątną kwadratu), nierównomierny krok czasu $\Delta t_s$ (jitter $> 10^{-6}\Delta t_s$) dla widm $\tilde{u}_\lambda(\mathbf{q}, \omega)$ lub oś `assumed_1ps` przy żądaniu częstotliwości w $\mathrm{Hz}$ oraz dyfuzji w $\mathrm{m^2\,s^{-1}}$ zwracają typowany błąd walidacji.
- **Unsupported combinations:** klasyfikacja defektów 5–7 na pojedynczym łańcuchu 1D, wyznaczanie współczynnika dyfuzji $D_{\mathrm{eff}}$ na szeregu nieprzechodzącym bramki liniowości log-log lub zbyt krótkim (zwraca `D_eff = null` z kodem `insufficient_sampling`), brak zainstalowanego pakietu `scipy.spatial` dla geometrii Voronoia/Delaunaya oraz wymuszenie `analysis_device="gpu"` zwracają jawny stan odmowy bez cichego przybliżenia.

---

(discrete-realization)=
## 8. Realizacja dyskretna w czterech torach obliczeniowych

| Solver | Urządzenie | Status | Realizacja danych źródłowych i analizy sieciowej |
|---|---|---|---|
| **FDM** | **CPU** | `implemented_partial` | Zaimplementowane presety `skyrmion_lattice` i periodyczna ewolucja FP64 z obrazami zdemagnetyzowanymi (`PeriodicTruncatedImages`). Analiza Voronoia/Delaunaya z kopiami PBC, $\psi_6/\psi_4$, $g(r)$, $S_R(\mathbf{k})$ i widma kolektywne działają na CPU FP64. |
| **FDM** | **GPU** | `implemented_partial` | Natywna ewolucja CUDA FDM FP64 dla dużych domen wieloskyrmionowych (np. $512\times 512$); analiza struktury sieci i dynamiki kolektywnej konsumuje wyekstrahowane trajektorie rdzeni na CPU FP64 bez obciążania pętli czasowej GPU. |
| **FEM** | **CPU** | `implemented_partial` | Siatki P1 dla pojedynczych warstw z okresowymi parami węzłów (`periodic_node_pairs`) oraz wielociałowych macierzy rozłącznych nanodysków vorteksowych (`disconnected_bodies`); detekcja w każdym dysku odbywa się po `object_id`, po czym wyniki są łączone w macierz oscylatorów. |
| **FEM** | **GPU** | `implemented_partial` | Natywne przebiegi CUDA FEM FP64 dla układów wielodyskowych i periodycznych komórek; postprocessing sieciowy i synchronizacji fazowej Kuramoto działa na CPU FP64 z pełnym provenance urządzenia GPU. |

---

(implementation-mapping)=
## 9. Mapa implementacji i modułów docelowych

- **Istniejące prymitywy w repozytorium:** `packages/fullmag-py/src/fullmag/init/textures.py` (`skyrmion_lattice`), `vortex_fit.py` (`compute_orbit_metrics`), `spatial_fft.py` (`compute_spatial_fft_mode_map`).
- **Moduły Python `fullmag.analysis.textures`:** `lattice.py` (grafy Voronoia/Delaunaya z kopiami PBC i wyłączeniem brzegu, $\psi_6/\psi_4$, łańcuchy 1D, pary dysklinacji 5–7 i obwód Burgersa, $g(r)$, $S_R(\mathbf{k})$, odkształcenie względem sieci odniesienia, separacja dysków i rdzeni vorteksów) oraz `collective.py` (usuwanie dryfu, obrotu i deformacji afinicznej, MSD w układzie laboratoryjnym i współporuszającym się z bramką dyfuzji, widma fononowe i synchronizacja Kuramoto).
- **API v2 i Control Room:** operacje `lattice` i `collective` w `POST /v2/analysis/textures/jobs`, binarne bloki wyników w `/v2/analysis/textures/results/{result_id}/blocks/{block_id}` oraz zakładka **`Lattice`** w module core `apps/control-room/src/modules/analysis-magnetic-textures/` (`order: 58`).

---

(validation)=
## 10. Strategia walidacji numerycznej i testów

1. **Idealne i obrócone sieci krystaliczne (Zadanie 11):** dla idealnej wewnętrznej sieci trójkątnej $\Psi_{6,\mathrm{coh}} > 0.999$, a dla sieci kwadratowej z filtrem pierwszej powłoki $\Psi_{4,\mathrm{coh}} > 0.999$ (bez fałszywych sąsiadów przekątniowych); obrót całej sieci o dowolny kąt zmienia argument $\arg\langle\psi_n\rangle$, zachowując moduł z dokładnością maszynową FP64.
2. **Defekty topologiczne sieci i wyłączenie brzegu (Zadanie 11):** syntetyczny wakans oraz wszyta dyslokacja (para 5–7) w sieci trójkątnej muszą zostać wykryte z niezerowym wektorem Burgersa $\lVert\mathbf{b}_{\mathrm{B}}\rVert \approx a_0$, podczas gdy skończony wycinek idealnej sieci o otwartych brzegach musi wykazać zero defektów wewnętrznych ($\delta z_i = 0$ dla wszystkich $i \in \{1, \dots, N_{\mathrm{int}}\}$).
3. **Niezmienniczość sztywnej translacji, obrotu i ścinania (Zadanie 12):** nałożenie jednorodnego dryfu $\mathbf{v}_0 t$, obrotu sztywnego lub jednorodnego ścinania na sieć daje $\tilde{\mathbf{u}}_j(t) = \mathbf{0}$ oraz $\mathrm{MSD}_{\mathrm{com}}(\tau) < 10^{-24}\,\mathrm{m^2}$, przy jednoczesnym dokładnym odzyskaniu zadanego tensora $\boldsymbol{\varepsilon}_{\mathrm{lat}}$.
4. **Fala fononowa w łańcuchu i przeciwfazowe orbity vorteksów (Zadanie 12):** syntetyczna fala podłużna/poprzeczna o zadanych $(q_0, f_0)$ w łańcuchu skyrmionów musi dać maksimum $\lvert\tilde{u}_\lambda(q, f)\rvert^2$ dokładnie w przedziale $(q_0, f_0)$ z właściwym kierunkiem propagacji, a para przeciwfazowych wirów ($\Delta\Phi = \pi$) musi dać $r_{\mathrm{sync}} = 0$ (wobec $r_{\mathrm{sync}} = 1$ dla synchronizacji w fazie).
5. **Status kwalifikacji runtime:** weryfikacja algorytmiczna odbywa się w `test_texture_lattice.py` i `test_texture_collective.py`; uruchomienia wieloskyrmionowe na GPU w Docker DEV i testy przeglądarkowe pozostają `NOT VERIFIED` (`docs/validation/magnetic-textures/README.md`).

---

(limitations)=
## 11. Ograniczenia

- Analiza Voronoia/Delaunaya jest zdefiniowana na płaskich przekrojach 2D (lub w rzucie jednej warstwy macierzy nanodysków); trójwymiarowe splątanie linii defektów i skręcenie sieci stożkowych w grubych kryształach B20 wymagają połączenia z wielopłaszczyznową analizą `depth.py` z noty `1081`.
- Geometria Voronoia/Delaunaya wymaga opcjonalnej grupy zależności `textures` (`scipy>=1.10,<2`); w środowisku bez SciPy wywołanie zwraca jawny błąd brakującej zależności.

---

(scientific-bibliography)=
## 12. Bibliografia naukowa

1. B. I. Halperin, D. R. Nelson, *Theory of Two-Dimensional Melting*, Phys. Rev. Lett. **41**, 121 (1978), https://doi.org/10.1103/PhysRevLett.41.121
2. J. Shibata, K. Shigeta, Y. Otani, *Dynamics of magnetostatically coupled vortices in magnetic nanodisks*, Phys. Rev. B **68**, 060402 (2003), https://doi.org/10.1103/PhysRevB.68.060402
3. S. Mühlbauer et al., *Skyrmion Lattice in a Chiral Magnet*, Science **323**, 915 (2009), https://doi.org/10.1126/science.1166767
4. X. Z. Yu et al., *Real-space observation of a two-dimensional skyrmion crystal*, Nature **465**, 901 (2010), https://doi.org/10.1038/nature09124
5. O. Petrova, O. Tchernyshyov, *Spin waves in a skyrmion crystal*, Phys. Rev. B **84**, 214433 (2011), https://doi.org/10.1103/PhysRevB.84.214433
6. M. Mochizuki, *Spin-Wave Modes and Their Intense Excitation Effects in Skyrmion Crystals*, Phys. Rev. Lett. **108**, 017601 (2012), https://doi.org/10.1103/PhysRevLett.108.017601
7. J.-V. Kim et al., *Collective excitations of skyrmions in confined geometries / one-dimensional chains*, Phys. Rev. B **93**, 174429 (2016), https://doi.org/10.1103/PhysRevB.93.174429
8. *Real-space observation of topological defect dynamics in a magnetic skyrmion lattice*, Nature Nanotechnol. (2025), https://doi.org/10.1038/s41565-025-01977-2

---

(source-code-index)=
## 13. Indeks kodu źródłowego i kotwic kontraktowych

| Plik | Symbol / Kotwica | Odpowiedzialność | Status |
|---|---|---|---|
| `packages/fullmag-py/src/fullmag/init/textures.py` | `skyrmion_lattice` | Generator stanu początkowego heksagonalnej i kwadratowej sieci skyrmionów (`PresetTexture` v2) | Istnieje |
| `packages/fullmag-py/src/fullmag/analysis/vortex_fit.py` | `compute_orbit_metrics` | Ekstrakcja fazy, promienia i częstości lokalnych orbit rdzeni vorteksów | Istnieje |
| `packages/fullmag-py/src/fullmag/analysis/spatial_fft.py` | `compute_spatial_fft_mode_map` | Przestrzenne mapy amplitudy i fazy FFT pól magnetyzacji | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/lattice.py` | `analyze_lattice` | Graf Voronoia/Delaunaya z PBC, wyłączenie brzegu, filtr kwadratu oraz $\psi_6, \psi_4, g(r), S_R(\mathbf{k})$ | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/lattice.py` | `compute_burgers_circuit` | Zamknięty obwód Burgersa wokół par dysklinacji 5–7 w sieci tekstur | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/collective.py` | `decompose_population_motion` | Separacja dryfu, obrotu sztywnego i odkształcenia afinicznego $\boldsymbol{\varepsilon}_{\mathrm{lat}}$ populacji | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/crystal_qualification.py` | `qualify_periodic_crystal` | Bramka skończonego okna sieci Bravaisa i zgodności PBC z wektorami falowymi | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/measured_delta_m.py` | `measure_delta_m` | Średnia zmiana magnetyzacji w ROI lub dysku rdzenia względem jawnego odniesienia | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/texture_sweep.py` | `population_window_drift` | Dopasowanie dryfu centroidu w pełnym oknie fizycznym, bez kwalifikacji stanu ustalonego | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/collective.py` | `compute_msd_and_diffusion` | Średnie przemieszczenie kwadratowe $\mathrm{MSD}_{\mathrm{com}}(\tau)$ i bramka kwalifikacji dyfuzji $D_{\mathrm{eff}}$ | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/collective.py` | `analyze_collective_modes` | Czasowo-przestrzenne widma fononowe i koherencja fazowa sieci/macierzy vorteksów | Zaimplementowane |
| `apps/control-room/src/modules/analysis-magnetic-textures/MagneticTexturesPlugin.tsx` | `magneticTexturesPlugin` | Zakładka `Lattice` w module core `analysis.magnetic-textures` (`order: 58`) | Zaimplementowane |
