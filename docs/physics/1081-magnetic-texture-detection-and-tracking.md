# 1081 — Detekcja, morfologia, przekroje FEM/FDM, śledzenie wielordzeniowe i dziennik zdarzeń tekstur magnetycznych

- **Status:** planowany kontrakt fizyczny i numeryczny w trakcie wdrożenia (`implemented_partial` dla istniejących obserwabli pojedynczego rdzenia oraz zorientowanego ładunku `0940`)
- **Data:** 2026-12-25
- **Właściciel kontraktu:** Fullmag core physics / Runner / Analyze Studio
- **Powiązane noty fizyczne:** [0940 — Ładunek topologiczny na siatkach FDM i FEM P1](0940-topological-charge-observable.md), [0970 — Próbkowanie monitorów planarnych](0970-planar-monitor-sampling-and-projection.md), [1040 — Obserwable MTJ i diagnostyka rdzenia vorteksu](1040-mtj-electrical-observables-spin-diode-and-vortex-diagnostics.md), [1080 — Spektroskopia wzbudzeń tekstur topologicznych](1080-topological-spin-texture-excitation-spectroscopy.md), [1082 — Sieci tekstur i dynamika kolektywna](1082-magnetic-texture-lattices.md), [1083 — Transport i rozpraszanie w falowodach](1083-waveguide-texture-transport-and-scattering.md)
- **Powiązane specyfikacje:** [Plan implementacji Magnetic Textures](../superpowers/plans/2026-12-25-magnetic-textures-plan.md), [35 — Magnetic Textures, API v2 i eksport PPTX](../specs/frontend-v2/35-topological-excitation-analysis-and-pptx-export.md), [capability-matrix-v0.md](../specs/capability-matrix-v0.md)

(problem-statement)=
## 1. Domena fizyczna i cel analizy

 Dotychczasowe funkcje śledzenia w Fullmagu — `track_skyrmion` dla pojedynczej warstwy FDM oraz `extract_vortex_core_state` dla pojedynczego dysku MTJ (`1040`) — wyznaczają jeden globalny środek w obszarze próbkowania. W obecności dwóch lub większej liczby rdzeni (np. dwóch skyrmionów zbliżających się do siebie z prędkościami $+10\,\mathrm{m\,s^{-1}}$ i $-10\,\mathrm{m\,s^{-1}}$) globalny moment gęstości ładunku topologicznego daje pozorny nieruchomy środek przy $Q_{\mathrm{tot}} \approx -2$. Ponadto przekroczenie szwu periodycznego (PBC), przecięcie niestrukturalnej siatki czworościennej FEM `Tet4` P1, wygięcie trójwymiarowej tuby skyrmionowej przez grubość warstwy oraz dynamiczna kreacja i anihilacja par wir–antywir ($V\text{–}AV$) wymagają rygorystycznego rozdzielenia:

1. niezmiennego identyfikatora obiektu geometrycznego sceny `object_id`,
2. lokalnego wykrycia w pojedynczej klatce przekroju `detection_id` (`TextureDetectionV1`),
3. przyczynowej trajektorii powiązanej w czasie `track_id` z segmentami ciągłości `segment_id` (`TextureTrackSampleV1`),
4. dziennika zdarzeń topologicznych (`TextureEventV1`), odróżniającego kandydata od potwierdzonego przełączenia lub anihilacji.

Niniejsza nota definiuje kanoniczny model matematyczny detekcji, morfologii, cięć FDM i FEM `Tet4` P1, łączenia profili grubościowych 3D, szycia szwów PBC, optymalnego śledzenia wielordzeniowego oraz planowanego monitora próbkowania `OutputIR::TextureMonitor`. Model rozróżnia jawnie stan zadany przy inicjalizacji (`authored_initial`), stan po relaksacji statycznej (`relaxed_equilibrium`, bez czasu fizycznego transportu) oraz chwilowy stan dynamiczny (`instantaneous_dynamic`).

---

(governing-equations)=
## 2. Równania rządzące i definicje obserwabli

### 2.1. Zorientowana baza przekroju, gęstość Berga–Lüschera i bilans segmentacji wielordzeniowej

Na zorientowanym nośniku płaskim $\Sigma$ przypisanym do konkretnego `object_id` przyjmujemy uporządkowaną bazę ortonormalną $(\mathbf{e}_u, \mathbf{e}_v, \mathbf{n})$ zgodną z notą `0940` (`xy`: $(+\hat{\mathbf{x}}, +\hat{\mathbf{y}}, +\hat{\mathbf{z}})$, `xz`: $(+\hat{\mathbf{x}}, +\hat{\mathbf{z}}, -\hat{\mathbf{y}})$, `yz`: $(+\hat{\mathbf{y}}, +\hat{\mathbf{z}}, +\hat{\mathbf{x}})$). Dla zorientowanej triangulacji aktywnego materiału o $N_\triangle$ trójkątach z unormowanymi wektorami magnetyzacji $(\mathbf{m}_{a,k}, \mathbf{m}_{b,k}, \mathbf{m}_{c,k})$ wyznaczamy podpisany kąt bryłowy $\Omega_k$, wkład ładunku $\Delta Q_k$, lokalny ładunek $i$-tego wydzielonego regionu tekstury $Q_i$ (z nieujemnymi wagami partycji $w_{ik} \ge 0$, $\sum_{i=1}^{N_{\mathrm{det}}} w_{ik} \le 1$, bez dublowania powierzchni na granicach działu wodnego *watershed*) oraz resztę bilansu $Q_{\mathrm{res}}$ poza przypisanymi rdzeniami:

```{math}
:label: eq-1081-support-frame-and-berg-luscher
\mathbf{n} = \mathbf{e}_u \times \mathbf{e}_v,
\qquad
\Omega_k = 2\,\operatorname{atan2}\!\left(\mathbf{m}_{a,k}\cdot(\mathbf{m}_{b,k}\times\mathbf{m}_{c,k}),\;1 + \mathbf{m}_{a,k}\cdot\mathbf{m}_{b,k} + \mathbf{m}_{b,k}\cdot\mathbf{m}_{c,k} + \mathbf{m}_{c,k}\cdot\mathbf{m}_{a,k}\right),
\qquad
\Delta Q_k = \frac{\Omega_k}{4\pi},
\qquad
Q_i = \sum_{k=1}^{N_\triangle} w_{ik}\,\Delta Q_k,
\qquad
Q_{\mathrm{res}} = Q_{\mathrm{tot}} - \sum_{i=1}^{N_{\mathrm{det}}} Q_i.
```

Wartość $Q_i$ na otwartym podobszarze wokół rdzenia nigdy nie jest zaokrąglana do liczby całkowitej. Krawędzie trójkąta o kącie geodezyjnym $\arccos(\mathbf{m}_\alpha\cdot\mathbf{m}_\beta) \ge \pi/2$ lub mianowniku bliskim zera (pary antypodalne) oznaczają próbkę flagą `under_resolved`.

### 2.2. Lokalny środek momentu ze znakiem, wirowość, polaryzacja, śrubowość i prawa transformacji znaków

Dla wydzielonego obiektu $i$ o dostatecznie dużym ładunku lokalnym ($\lvert Q_i\rvert \ge Q_{\min}$, domyślnie $0.15$) definiujemy środek pierwszego momentu ładunku ze znakiem $\mathbf{R}_i$ względem środków geometrycznych trójkątów $\mathbf{r}_k$. Na zorientowanej zamkniętej pętli dyskretnej $\Gamma_i$ o $N_\Gamma$ segmentach wokół rdzenia (gdzie składowa styczna do płaszczyzny przekroju spełnia $\lVert \mathbf{m}_\parallel \rVert \ge m_{\parallel,\min}$) obliczamy liczbę nawinięcia $W_i$ z głównych przyrostów azymutu $\Delta\phi_l \in (-\pi, \pi]$, polaryzację rdzenia $P_i$ względem normalnej przekroju $\mathbf{n}$ oraz śrubowość $\gamma_{\mathrm{hel},i}$:

```{math}
:label: eq-1081-signed-moment-and-vortex-winding
\mathbf{R}_i = \frac{\sum_{k=1}^{N_\triangle} w_{ik}\,\Delta Q_k\,\mathbf{r}_k}{Q_i},
\qquad
W_i = \frac{1}{2\pi}\sum_{l=1}^{N_\Gamma} \operatorname{Arg}\!\left(\mathrm{e}^{\mathrm{i}\Delta\phi_l}\right),
\qquad
P_i = \operatorname{sgn}\!\left(\mathbf{m}(\mathbf{R}_i)\cdot\mathbf{n}\right),
\qquad
\gamma_{\mathrm{hel},i} = \operatorname{Arg}\!\left(\sum_{l=1}^{N_\Gamma} \mathrm{e}^{\mathrm{i}(\phi_l - W_i\varphi_l)}\right).
```

Dla tekstur o małym ładunku całkowitym ($\lvert Q_i\rvert < Q_{\min}$, np. skyrmionium z dwoma przeciwnymi pierścieniami $Q_{\mathrm{in}} + Q_{\mathrm{out}} \approx 0$ lub symetryczny pas domenowy) środek momentu ładunku jest oznaczany jako niedostępny, a detektor udostępnia niezależnie środek geometryczny konturu $\mathbf{R}_{\mathrm{geom},i}$ oraz subpikselowe dopasowanie profilu rdzenia vorteksu. Cyrkulacja vorteksu ($W_i = +1$) wynosi $C_i = \operatorname{sgn}(\sin\gamma_{\mathrm{hel},i}) \in \{-1, +1\}$, natomiast dla bimeronu wyznaczana jest para sparowanych pół-rdzeni o przeciwnych znakach składowej płaszczyznowej wraz z osią dipolową.

**Transformacje znaków (rozróżnienie fizyki od sposobu obserwacji):**
- **Fizyczne odwrócenie magnetyzacji** $\mathbf{m}(\mathbf{r}) \mapsto -\mathbf{m}(\mathbf{r})$ przy ustalonej bazie przekroju $(\mathbf{e}_u, \mathbf{e}_v, \mathbf{n})$ zmienia znaki: $P_i \mapsto -P_i$, $Q_i \mapsto -Q_i$, $C_i \mapsto -C_i$, przesuwa śrubowość $\gamma_{\mathrm{hel},i} \mapsto \gamma_{\mathrm{hel},i} + \pi \pmod{2\pi}$, a zachowuje wirowość $W_i \mapsto +W_i$.
- **Zmiana orientacji przekroju (patrzenie z przeciwnej strony)** $(\mathbf{e}_u, \mathbf{e}_v, \mathbf{n}) \mapsto (\mathbf{e}_v, \mathbf{e}_u, -\mathbf{n})$ przy niezmienionym fizycznym polu $\mathbf{m}(\mathbf{r})$ zmienia orientację wszystkich trójkątów i pętli: $P_i \mapsto -P_i$, $Q_i \mapsto -Q_i$ oraz $W_i \mapsto -W_i$.

### 2.3. Morfologia konturu, tensor kształtu i szerokość ściany domenowej

Z zamkniętego izokonturu $\partial\Sigma_i$ (wyznaczonego na poziomie $m_n(\mathbf{r}) = \mathbf{m}(\mathbf{r})\cdot\mathbf{n} = m_{\mathrm{iso}}$, domyślnie $m_{\mathrm{iso}} = 0$ dla skyrmionu w tle $m_n = \mp 1$ oraz $m_{\mathrm{iso}} = \frac{1}{2}P_i$ dla rdzenia vorteksu) obliczamy pole powierzchni $A_i$, obwód $L_i$, promień równoważny $r_{\mathrm{eq},i}$, bezwymiarową kolistość $\mathcal{K}_i \in (0, 1]$, tensor drugiego momentu geometrycznego $\mathbf{I}_{\mathrm{geom},i}$ (którego wartości własne $\lambda_{1,i} \ge \lambda_{2,i}$ dają półosie elipsy równoważnej $a_i = 2\sqrt{\lambda_{1,i}}$, $b_i = 2\sqrt{\lambda_{2,i}}$ i kąt orientacji osi wielkiej) oraz szerokość ściany $\Delta_{w,i}$ z nachylenia profilu kąta polarnego $\theta(r) = \arccos(P_{\mathrm{bg}}\,m_n(r))$ na promieniu przejścia:

```{math}
:label: eq-1081-morphology-and-wall-profile
r_{\mathrm{eq},i} = \sqrt{\frac{A_i}{\pi}},
\qquad
\mathcal{K}_i = \frac{4\pi A_i}{L_i^2},
\qquad
\mathbf{I}_{\mathrm{geom},i} = \frac{1}{A_i}\int_{\Sigma_i} (\mathbf{r}_\perp - \mathbf{R}_{\mathrm{geom},i})\otimes(\mathbf{r}_\perp - \mathbf{R}_{\mathrm{geom},i})\,\mathrm{d}A,
\qquad
\Delta_{w,i} = \frac{2}{\left\lvert (\mathrm{d}\theta/\mathrm{d}r)_{r=r_{\mathrm{eq},i}}\right\rvert}.
```

Kontur przecięty granicą próbki lub otworu otrzymuje flagę `edge_clipped` i nie podlega dopasowaniu zamkniętej elipsy bez jawnego ostrzeżenia. Dla skyrmionium wyznaczane są osobno promień wewnętrzny $R_{\mathrm{in},i}$ i zewnętrzny $R_{\mathrm{out},i}$.

### 2.4. Dokładne przecięcie czworościanów FEM `Tet4` P1 i geometria tub grubościowych 3D

Dla przekroju FDM `midplane` bez jawnej współrzędnej ani indeksu wybierana jest istniejąca warstwa o indeksie `N // 2`, gdzie `N` jest liczbą warstw wzdłuż osi prostopadłej do przekroju. Przy parzystym `N` płaszczyzna środkowa leży na granicy dwóch komórek i wybierana jest warstwa po stronie większej współrzędnej kartezjańskiej. Środek warstwy o indeksie `k` leży w `origin + (k + 0.5) * cell_size`, w metrach. Jawna współrzędna wybiera komórkę przez `floor((coordinate - origin) / cell_size)` i musi leżeć w zakresie siatki w ścieżce live. Jawny indeks wybiera wskazaną warstwę. Do porównania live z archiwum należy przekazać ten sam indeks i te same parametry detekcji.

Na regularnej siatce FDM płytka komórkowa $(I, J)$ należy do przekroju obiektu wyłącznie wtedy, gdy wszystkie jej cztery narożniki należą do maski danego `object_id`. Na niestrukturalnej siatce FEM `Tet4` P1 płaszczyzna przekroju $d(\mathbf{r}) = (\mathbf{r} - \mathbf{r}_0)\cdot\mathbf{n} = 0$ przecina czworościany właściciela `object_id` wzdłuż krawędzi $(\alpha, \beta)$ o przeciwnych znakach odległości podpisanej ($d_\alpha d_\beta \le 0$, $d_\alpha \neq d_\beta$). Punkt przecięcia i znormalizowana magnetyzacja na krawędzi są wyznaczane dokładną interpolacją barycentryczną P1 z deduplikacją współdzielonych krawędzi i zorientowaniem wielokąta (trójkąta lub podzielonego czworokąta) zgodnie z $\mathbf{n}$. Dla stosu przekrojów po współrzędnej grubościowej $z \in [z_{\min}, z_{\max}]$ ($L_z = z_{\max} - z_{\min} > 0$) powiązane rdzenie tworzą trójwymiarową tubę skyrmionową lub linię vorteksu charakteryzowaną wektorem pochylenia $\mathbf{t}_{\mathrm{tilt},i}$, maksymalnym ugięciem łukowym $B_{\mathrm{bow},i}$ względem cięciwy liniowej $\mathbf{R}_{\mathrm{lin},i}(z)$ oraz całkowitym skrętem śrubowości $\Delta\gamma_{\mathrm{twist},i}$:

```{math}
:label: eq-1081-fem-tet4-barycentric-cut-and-depth
\lambda_{\alpha\beta} = \frac{d_\alpha}{d_\alpha - d_\beta},
\qquad
\mathbf{m}_{\alpha\beta} = \frac{\mathbf{M}_\alpha + \lambda_{\alpha\beta}(\mathbf{M}_\beta - \mathbf{M}_\alpha)}{\left\lVert \mathbf{M}_\alpha + \lambda_{\alpha\beta}(\mathbf{M}_\beta - \mathbf{M}_\alpha)\right\rVert},
\qquad
\mathbf{t}_{\mathrm{tilt},i} = \frac{\mathbf{R}_i(z_{\max}) - \mathbf{R}_i(z_{\min})}{L_z},
\qquad
B_{\mathrm{bow},i} = \max_{z} \left\lVert \mathbf{R}_i(z) - \mathbf{R}_{\mathrm{lin},i}(z)\right\rVert,
\qquad
\Delta\gamma_{\mathrm{twist},i} = \gamma_{\mathrm{hel},i}(z_{\max}) - \gamma_{\mathrm{hel},i}(z_{\min}).
```

Lokalny zanik detekcji pomiędzy dwiema płaszczyznami $z$ raportuje przerwę ciągłości przekroju, lecz nie jest automatycznie klasyfikowany jako fizyczny punkt Blocha bez pełnej trójwymiarowej weryfikacji objętościowej.

Dla periodycznego przekroju FEM krawędzie na przeciwległych ścianach są łączone tylko wtedy, gdy ich końce pokrywają się po przesunięciu o zadany wektor okresu i zgadzają się wartości magnetyzacji. Niezgodny szew wymaga poprawienia siatki lub danych. Nie jest traktowany jako połączenie materiału. Cięcie i wykrywanie granic zachowują identyfikator obiektu.


### 2.5. Szycie szwów periodycznych (PBC), śledzenie 1-do-1, margines niejednoznaczności i prędkość przyczynowa

Gdy metadane modelu deklarują periodyczność wzdłuż wektorów sieci $(\mathbf{L}_1, \mathbf{L}_2)$, graf sąsiedztwa segmentacji łączy komórki lub krawędzie przez szew periodyczny **przed** obliczeniem środka $\mathbf{R}_i$, eliminując sztuczne rozbicie jednego rdzenia na dwie połówki po przeciwnych stronach domeny. W kolejnych zaakceptowanych chwilach $t_{n-1} < t_n$ położenie rozwinięte $\mathbf{R}_i^{\mathrm{unw}}(t_n)$ akumuluje całkowite przesunięcia obrazu okresowego $(n_{1,i}, n_{2,i}) \in \mathbb{Z}^2$, a prędkość przyczynowa $\mathbf{v}_i(t_n)$ używa różnicy wstecznej (z wartością pustą `null` dla pierwszej próbki po luce `missing_frame`). Powiązanie aktywnych śladów $i$ z nowymi detekcjami $j$ minimalizuje macierz kosztu $C_{ij}$ metodą przypisania liniowego (algorytm węgierski) w obrębie bramki kinematycznej $\sigma_{\mathrm{gate}}$, z kontrolą marginesu niejednoznaczności $\Delta C_{\mathrm{amb},i}$ pomiędzy drugim najlepszym kosztem $C_{i,(2)}$ a kosztem wybranym $C_{i,(1)}$:

```{math}
:label: eq-1081-pbc-tracking-cost-and-velocity
\mathbf{R}_i^{\mathrm{unw}}(t_n) = \mathbf{R}_i^{\mathrm{wrap}}(t_n) + n_{1,i}\mathbf{L}_1 + n_{2,i}\mathbf{L}_2,
\qquad
\mathbf{v}_i(t_n) = \frac{\mathbf{R}_i^{\mathrm{unw}}(t_n) - \mathbf{R}_i^{\mathrm{unw}}(t_{n-1})}{t_n - t_{n-1}},
\qquad
C_{ij} = \frac{\left\lVert \mathbf{R}_j^{\mathrm{cand}} - \hat{\mathbf{R}}_i\right\rVert^2}{\sigma_{\mathrm{gate}}^2} + \lambda_Q\left\lvert Q_j - Q_i\right\rvert + \lambda_r\frac{\left\lvert r_{\mathrm{eq},j} - r_{\mathrm{eq},i}\right\rvert}{r_{\mathrm{eq},i}},
\qquad
\Delta C_{\mathrm{amb},i} = C_{i,(2)} - C_{i,(1)}.
```

Dla skośnej komórki okresowej wybierany jest obraz o najmniejszej odległości euklidesowej w bazie okresów. Zaokrąglenie każdej współrzędnej ułamkowej niezależnie może wskazać inny obraz. Remis najbliższych obrazów jest oznaczany jako niejednoznaczny. Gdy przemieszczenie pomiędzy zapisami przekracza zakres rozróżnialny przez PBC, sam wybór najbliższego obrazu nie pozwala odzyskać rzeczywistej liczby przejść przez domenę.

Jeżeli $\Delta C_{\mathrm{amb},i} \le \tau_{\mathrm{amb}}$ (remis dwóch identycznych rdzeni po zbyt dużej przerwie czasowej), algorytm **nie wymusza** zachowania `track_id`, lecz zamyka bieżący segment z kodem `ambiguous`, rozpoczyna nowe segmenty i rejestruje zdarzenie w dzienniku (`birth`, `exit_roi`, `edge_escape`, `annihilation_candidate`, `polarity_switch`, `pair_creation`, `pair_annihilation`, `merged_detection`, `lost`). Potwierdzenie mechanizmu przełączenia rdzenia za pośrednictwem pary wir–antywir ($V\text{–}AV$, Van Waeyenberge et al. 2006; Gliga et al. 2010) wymaga czasowo rozdzielonej kreacji pary o zgodnych lokalnych wirowościach $W = +1, -1$ i sumarycznie zachowanym ładunku lokalnym przed anihilacją.

---

(symbols-and-si-units)=
## 3. Tabela symboli i jednostek SI

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $\mathbf{e}_u$ | Pierwszy wektor jednostkowy w płaszczyźnie zorientowanego przekroju | $1$ |
| $\mathbf{e}_v$ | Drugi wektor jednostkowy w płaszczyźnie zorientowanego przekroju | $1$ |
| $\mathbf{n}$ | Jednostkowy wektor normalny zorientowanego przekroju | $1$ |
| $\Omega_k$ | Podpisany kąt bryłowy na sferze jednostkowej dla trójkąta $k$ | $\mathrm{sr}$ |
| $\mathbf{m}_{a,k}$ | Unormowana magnetyzacja w pierwszym wierzchołku trójkąta $k$ | $1$ |
| $\mathbf{m}_{b,k}$ | Unormowana magnetyzacja w drugim wierzchołku trójkąta $k$ | $1$ |
| $\mathbf{m}_{c,k}$ | Unormowana magnetyzacja w trzecim wierzchołku trójkąta $k$ | $1$ |
| $\Delta Q_k$ | Dyskretny wkład ładunku topologicznego trójkąta $k$ | $1$ |
| $Q_i$ | Lokalny ładunek topologiczny przypisany do detekcji $i$ | $1$ |
| $Q_{\mathrm{tot}}$ | Całkowity ładunek topologiczny na badanym przekroju obiektu | $1$ |
| $Q_{\mathrm{res}}$ | Reszta bilansu ładunku topologicznego poza wydzielonymi detekcjami | $1$ |
| $k$ | Indeks zorientowanego trójkąta na przekroju | $1$ |
| $N_\triangle$ | Całkowita liczba aktywnych trójkątów na przekroju | $1$ |
| $w_{ik}$ | Nieujemna waga przynależności trójkąta $k$ do detekcji $i$ | $1$ |
| $i$ | Indeks wydzielonej detekcji lub aktywnego śladu | $1$ |
| $N_{\mathrm{det}}$ | Liczba wydzielonych detekcji tekstur w bieżącej klatce | $1$ |
| $\mathbf{R}_i$ | Środek pierwszego momentu ładunku ze znakiem dla detekcji $i$ | $\mathrm{m}$ |
| $\mathbf{r}_k$ | Środek geometryczny trójkąta $k$ w układzie świata lub przekroju | $\mathrm{m}$ |
| $W_i$ | Liczba nawinięcia fazy płaszczyznowej wokół rdzenia $i$ | $1$ |
| $l$ | Indeks segmentu dyskretnego zamkniętego konturu $\Gamma_i$ | $1$ |
| $N_\Gamma$ | Liczba segmentów zamkniętego konturu wokół rdzenia | $1$ |
| $\Delta\phi_l$ | Główny przyrost kąta magnetyzacji płaszczyznowej na segmencie $l$ | $\mathrm{rad}$ |
| $P_i$ | Polaryzacja rdzenia detekcji $i$ względem normalnej $\mathbf{n}$ | $1$ |
| $\mathbf{m}$ | Znormalizowany trójwymiarowy wektor pola magnetyzacji | $1$ |
| $\gamma_{\mathrm{hel},i}$ | Helikalność (śrubowość) detekcji $i$ | $\mathrm{rad}$ |
| $\phi_l$ | Azymut składowej płaszczyznowej magnetyzacji w punkcie $l$ konturu | $\mathrm{rad}$ |
| $\varphi_l$ | Kąt biegunowy położenia punktu $l$ konturu względem środka rdzenia | $\mathrm{rad}$ |
| $r_{\mathrm{eq},i}$ | Promień koła o polu równym polu izokonturu detekcji $i$ | $\mathrm{m}$ |
| $A_i$ | Pole powierzchni zamkniętego izokonturu detekcji $i$ | $\mathrm{m^2}$ |
| $\mathcal{K}_i$ | Bezwymiarowy współczynnik kolistości izokonturu detekcji $i$ | $1$ |
| $L_i$ | Obwód zamkniętego izokonturu detekcji $i$ | $\mathrm{m}$ |
| $\mathbf{I}_{\mathrm{geom},i}$ | Tensor drugiego momentu geometrycznego obszaru $\Sigma_i$ | $\mathrm{m^2}$ |
| $\Sigma_i$ | Wnętrze zamkniętego izokonturu detekcji $i$ | $\mathrm{m^2}$ |
| $\mathbf{r}_\perp$ | Wektor położenia w płaszczyźnie przekroju | $\mathrm{m}$ |
| $\mathbf{R}_{\mathrm{geom},i}$ | Środek geometryczny obszaru izokonturu $\Sigma_i$ | $\mathrm{m}$ |
| $\mathrm{d}A$ | Element pola powierzchni na przekroju płaskim | $\mathrm{m^2}$ |
| $\Delta_{w,i}$ | Szerokość ściany domenowej profilu radialnego tekstury $i$ | $\mathrm{m}$ |
| $\theta$ | Kąt polarny magnetyzacji w profilu radialnym tekstury | $\mathrm{rad}$ |
| $r$ | Odległość radialna od środka tekstury w płaszczyźnie przekroju | $\mathrm{m}$ |
| $\lambda_{\alpha\beta}$ | Współczynnik barycentryczny przecięcia krawędzi $(\alpha, \beta)$ czworościanu | $1$ |
| $d_\alpha$ | Podpisana odległość wierzchołka $\alpha$ od płaszczyzny przekroju | $\mathrm{m}$ |
| $d_\beta$ | Podpisana odległość wierzchołka $\beta$ od płaszczyzny przekroju | $\mathrm{m}$ |
| $\mathbf{m}_{\alpha\beta}$ | Znormalizowana magnetyzacja w punkcie przecięcia krawędzi $(\alpha, \beta)$ | $1$ |
| $\mathbf{M}_\alpha$ | Wektor magnetyzacji węzłowej P1 w wierzchołku $\alpha$ | $\mathrm{A\,m^{-1}}$ |
| $\mathbf{M}_\beta$ | Wektor magnetyzacji węzłowej P1 w wierzchołku $\beta$ | $\mathrm{A\,m^{-1}}$ |
| $\mathbf{t}_{\mathrm{tilt},i}$ | Bezjednostkowy wektor pochylenia osi tuby 3D między powierzchniami warstwy | $1$ |
| $z_{\max}$ | Górna współrzędna przekroju w stosie grubościowym | $\mathrm{m}$ |
| $z_{\min}$ | Dolna współrzędna przekroju w stosie grubościowym | $\mathrm{m}$ |
| $L_z$ | Rozpiętość grubościowa analizowanego stosu przekrojów | $\mathrm{m}$ |
| $B_{\mathrm{bow},i}$ | Maksymalne boczne ugięcie łukowe osi tuby 3D względem cięciwy | $\mathrm{m}$ |
| $z$ | Współrzędna wzdłuż osi grubościowej warstwy | $\mathrm{m}$ |
| $\mathbf{R}_{\mathrm{lin},i}$ | Cięciwa liniowa łącząca położenia rdzenia w $z_{\min}$ i $z_{\max}$ | $\mathrm{m}$ |
| $\Delta\gamma_{\mathrm{twist},i}$ | Różnica śrubowości tekstury pomiędzy górną i dolną powierzchnią | $\mathrm{rad}$ |
| $\mathbf{R}_i^{\mathrm{unw}}$ | Rozwinięte położenie rdzenia po uwzględnieniu przejść przez szwy PBC | $\mathrm{m}$ |
| $\mathbf{R}_i^{\mathrm{wrap}}$ | Położenie rdzenia zredukowane do podstawowej komórki obliczeniowej | $\mathrm{m}$ |
| $t_n$ | Czas fizyczny bieżącej zaakceptowanej próbki $n$ | $\mathrm{s}$ |
| $t_{n-1}$ | Czas fizyczny poprzedniej ciągłej próbki w tym samym segmencie | $\mathrm{s}$ |
| $n_{1,i}$ | Całkowita liczba przekroczeń pierwszego okresu sieci PBC | $1$ |
| $\mathbf{L}_1$ | Pierwszy wektor translacji komórki okresowej PBC | $\mathrm{m}$ |
| $n_{2,i}$ | Całkowita liczba przekroczeń drugiego okresu sieci PBC | $1$ |
| $\mathbf{L}_2$ | Drugi wektor translacji komórki okresowej PBC | $\mathrm{m}$ |
| $\mathbf{v}_i$ | Przyczynowy wektor prędkości chwilowej rdzenia $i$ | $\mathrm{m\,s^{-1}}$ |
| $C_{ij}$ | Bezwymiarowy koszt przypisania śladu $i$ do kandydata detekcji $j$ | $1$ |
| $\mathbf{R}_j^{\mathrm{cand}}$ | Położenie kandydata detekcji $j$ w obrazie okresowym najbliższym predykcji | $\mathrm{m}$ |
| $\hat{\mathbf{R}}_i$ | Przewidywane położenie śladu $i$ w chwili $t_n$ | $\mathrm{m}$ |
| $\sigma_{\mathrm{gate}}$ | Promień przestrzennej bramki kojarzenia kandydatów | $\mathrm{m}$ |
| $\lambda_Q$ | Waga zgodności lokalnego ładunku topologicznego w koszcie przypisania | $1$ |
| $Q_j$ | Lokalny ładunek topologiczny kandydata detekcji $j$ | $1$ |
| $\lambda_r$ | Waga zgodności promienia równoważnego w koszcie przypisania | $1$ |
| $r_{\mathrm{eq},j}$ | Promień równoważny kandydata detekcji $j$ | $\mathrm{m}$ |
| $\Delta C_{\mathrm{amb},i}$ | Margines niejednoznaczności między drugą i pierwszą hipotezą przypisania | $1$ |
| $C_{i,(2)}$ | Koszt drugiej najlepszej hipotezy przypisania dla śladu $i$ | $1$ |
| $C_{i,(1)}$ | Koszt najlepszej hipotezy przypisania dla śladu $i$ | $1$ |

---

(assumptions-and-validity)=
## 4. Założenia i granice ważności

1. **Niezależność od warstwy renderowania:** detekcja i śledzenie operują wyłącznie na zweryfikowanych polach magnetyzacji oraz dokładnej geometrii FDM lub FEM `Tet4` P1. Decymacja strzałek w viewporcie, powiększenie kamery, płaszczyzny obcięcia shaderów ani piksele ekranu nigdy nie wchodzą do obliczeń.
2. **Zakres dyskretyzacji FEM:** dokładne cięcie płaszczyznowe z gwarancją zgodności z `compute_oriented_charge` (`0940`) obejmuje w bieżącym wydaniu czworościany `Tet4` pierwszego rzędu (P1). Elementy wyższych rzędów (`P2`) oraz niezwalidowane bryły mieszane bez certyfikowanej triangulacji przekroju zwracają jawny kod `unsupported_geometry`.
3. **Warunek Nyquista dla śledzenia przez szew PBC:** jednoznaczne rozwinięcie obrazu okresowego $(n_{1,i}, n_{2,i})$ wymaga, aby przemieszczenie pojedynczego rdzenia pomiędzy sąsiednimi próbkami spełniało $\lVert \mathbf{v}_i\rVert (t_n - t_{n-1}) < \frac{1}{2}\min(\lVert\mathbf{L}_1\rVert, \lVert\mathbf{L}_2\rVert)$ oraz było mniejsze od połowy lokalnego odstępu między identycznymi rdzeniami; przekroczenie tego progu przerywa segment z kodem `ambiguous`.
4. **Zakaz wyliczania prędkości na osi czasu `assumed_1ps` lub krokach minimalizatora:** iteracje algorytmów relaksacji (`projected_gradient_bb`, `nonlinear_cg`) oraz archiwa pozbawione fizycznych znaczników czasu (`time_kind = "assumed_1ps"`) dopuszczają wyłącznie statyczną detekcję i morfologię; żądanie prędkości w $\mathrm{m\,s^{-1}}$ lub widm w $\mathrm{Hz}$ jest blokowane.

---

(python-api)=
## 5. Publiczne API Python i przykład przepływu `# %%`

Planowane próbkowanie podczas symulacji rejestruje się w `study.monitors.add_textures(...)`, natomiast analiza wsadowa i strumieniowa na zapisanych danych korzysta z `fullmag.analysis`.

### 5.1. Wykonywalny wzorzec przepływu (`# %%`)

```python
# %% 1. Konfiguracja badania z dwoma skyrmionami i planowanym monitorem tekstur
import fullmag as fm

study = fm.study("two_skyrmions_opposing_motion_tracking")
study.engine("fdm")
study.device("auto", precision="double")
study.mode("strict")
study.cell(2.5e-9, 2.5e-9, 2.0e-9)
study.pbc(x=True, y=False, z=False)

track = study.geometry(
    fm.Box(size=(200e-9, 100e-9, 2e-9), name="nanotrack"),
    name="nanotrack",
    object_id="nanotrack",
)
track.Ms = 5.8e5
track.Aex = 1.5e-11
track.Dind = 3.0e-3
track.Ku1 = 0.8e6
track.anisU = (0.0, 0.0, 1.0)
track.alpha = 0.02
track.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))

study.b_ext(0.0, 0.0, 0.05)

# %% 2. Etapy relaksacji i dynamiki czasowej z próbkowaniem pola
study.stages.add_relax(
    stage_id="relax",
    algorithm="projected_gradient_bb",
    max_steps=20_000,
    tolT=1e-6,
)
study.stages.add_run(
    stage_id="propagate",
    until=2.0e-9,
)

# %% 3. Kontrakt konfiguracji monitora tekstur i śledzenia wielordzeniowego
texture_monitor_spec = {
    "name": "track_skyrmion_pair",
    "stage_id": "propagate",
    "object_id": "nanotrack",
    "plane": "xy",
    "every_s": 2.0e-11,
    "storage_policy": "replayable",
    "texture_family": "skyrmion",
    "analysis_device": "cpu",
}
tracking_config_spec = {
    "min_abs_charge": 0.15,
    "max_speed_m_per_s": 250.0,
    "ambiguity_margin_min": 0.25,
    "stitch_pbc": True,
}
```

### 5.2. Wyczerpująca tabela parametrów publicznego API

(contract-1081-texture-monitor-ir)=
(contract-1081-multi-core-detector-morphology)=
(contract-1081-watershed-segmentation-and-tracker)=
(contract-1081-fem-tet4-section-and-depth-tubes)=
(contract-1081-pbc-stitching-and-event-journal)=

| Parametr | Typ | Domyślny | Jednostka SI | Walidacja | Znaczenie | Wsparcie backendów | Destynacja `ProblemIR` |
|---|---|---|---|---|---|---|---|
| `TextureMonitor.name` | `str` | `required` | $1$ | Niepusty ciąg znaków ASCII/UTF-8 | Nazwa monitora tekstur w etapie badania | FDM/FEM CPU/GPU (źródło) + CPU (analiza) | `study.sampling.outputs[].texture_monitor.name` |
| `TextureMonitor.object_id` | `str` | `required` | $1$ | Istniejący `object_id` obiektu magnetycznego | Docelowy obiekt sceny podlegający maskowaniu przekroju | FDM/FEM CPU/GPU (źródło) + CPU (analiza) | `study.sampling.outputs[].texture_monitor.object_id` |
| `TextureMonitor.plane` | `str` | `"xy"` | $1$ | `"xy"`, `"xz"`, `"yz"` lub `"auto"` | Orientacja kanonicznej płaszczyzny przekroju $(\mathbf{e}_u, \mathbf{e}_v, \mathbf{n})$ | FDM/FEM CPU/GPU (źródło) + CPU (analiza) | `study.sampling.outputs[].texture_monitor.support.plane` |
| `TextureMonitor.every_s` | `float` | `required` | $\mathrm{s}$ | Skończona wartość `every_s > 0.0` | Okres próbkowania zaakceptowanych stanów czasowych | FDM/FEM CPU/GPU (źródło) + CPU (analiza) | `study.sampling.outputs[].texture_monitor.every_s` |
| `TextureMonitor.storage_policy` | `str` | `"replayable"` | $1$ | `"preview"`, `"tracks"` lub `"replayable"` | Polityka trwałości oraz obsługi przeciążenia kolejki | FDM/FEM CPU/GPU (źródło) + CPU (analiza) | `study.sampling.outputs[].texture_monitor.storage_policy` |
| `TextureMonitor.texture_family` | `str` | `"auto"` | $1$ | `"auto"`, `"vortex"`, `"skyrmion"` lub `"lattice"` | Oczekiwana rodzina tekstur dla detektora i walidacji | FDM/FEM CPU/GPU (źródło) + CPU (analiza) | `study.sampling.outputs[].texture_monitor.texture_family` |
| `TextureMonitor.analysis_device` | `str` | `"cpu"` | $1$ | `"cpu"` lub `"auto"` (`"gpu"` odrzucane fail-closed w v1) | Żądane urządzenie wykonawcze procesu detekcji i śledzenia | Postprocesor CPU FP64 | `study.sampling.outputs[].texture_monitor.analysis_device` |
| `TextureDetectionConfig.min_abs_charge` | `float` | `0.15` | $1$ | `0.0 < min_abs_charge <= 1.0` | Minimalny moduł ładunku $\lvert Q_i\rvert$ wymagany dla środka momentu | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.textures.detection.min_abs_charge` |
| `TextureDetectionConfig.iso_level` | `float` | `0.0` | $1$ | `-1.0 < iso_level < 1.0` | Poziom składowej normalnej $m_n$ definiujący zamknięty izokontur | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.textures.detection.iso_level` |
| `TextureTrackingConfig.max_speed_m_per_s` | `float` | `500.0` | $\mathrm{m\,s^{-1}}$ | `max_speed_m_per_s > 0.0` | Maksymalna fizyczna prędkość rdzenia wyznaczająca promień bramki $\sigma_{\mathrm{gate}}$ | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.textures.tracking.max_speed_m_per_s` |
| `TextureTrackingConfig.ambiguity_margin_min` | `float` | `0.20` | $1$ | `ambiguity_margin_min >= 0.0` | Minimalny margines kosztu $\Delta C_{\mathrm{amb}}$ dla zachowania `track_id` | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.textures.tracking.ambiguity_margin_min` |
| `TextureMonitorConfig.min_abs_mz` | `float` | `0.5` | $1$ | Skończone, $0 \leq \text{min\_abs\_mz} \leq 1$ | Minimalna amplituda magnetyzacji normalnej w rdzeniu | FDM/FEM CPU/GPU (źródło), CPU (analiza) | `study.sampling.outputs[].texture_monitor.config.min_abs_mz` |
| `TextureMonitorConfig.charge_threshold` | `float` | `0.25` | $1$ | Skończone, $0 < \text{charge\_threshold} \leq 2$ | Minimalny moduł ładunku basenu | FDM/FEM CPU/GPU (źródło), CPU (analiza) | `study.sampling.outputs[].texture_monitor.config.charge_threshold` |
| `TextureMonitorConfig.max_cores` | `int albo None` | `None` | $1$ | Liczba całkowita co najmniej 1 lub `None` | Maksymalna liczba basenów przed parowaniem | FDM/FEM CPU/GPU (źródło), CPU (analiza) | `study.sampling.outputs[].texture_monitor.config.max_cores` |
| `TextureMonitorConfig.power` | `float` | `4.0` | $1$ | Skończone i dodatnie | Wykładnik wagi dopasowania rdzenia wiru | FDM/FEM CPU/GPU (źródło), CPU (analiza) | `study.sampling.outputs[].texture_monitor.config.power` |

Konfigurację monitora można przekazać do postprocessingu jako wynik `monitor.config.to_ir()` w argumencie `config`. `TextureConfigV1.from_dict` mapuje próg amplitudy na `min_core_abs_mn` i próg wiru `vortex_min_abs_mn`, próg ładunku na `min_local_charge`, a wykładnik na `vortex_weight_power`. Limit `max_cores` zachowuje baseny o największym module ładunku. Remisy rozstrzyga położenie rdzenia w porządku leksykograficznym. Wartość graniczna progu jest przyjmowana. Basen bez skończonego ładunku nie bierze udziału w wyborze. Jeżeli nie da się obliczyć ładunku całego przekroju, detektor zwraca wynik o nieidentyfikowalnej jakości bez detekcji. Ładunek odrzuconych basenów pozostaje w reszcie bilansu.

Wykładnik `power` wpływa na wagi lokalnego dopasowania wiru i zastępczego centroidu. Dla skyrmionu środek nadal wynika z momentu ładunku. Podgląd FDM korzysta z pełnego detektora, gdy wybór progowy lub limit wymaga odrzucenia rdzeni. Konfiguracja live jest częścią checkpointu i jej zmiana przerywa kontynuację segmentu. Regresje wyboru i zgodności konfiguracji obejmuje `test_core_limit_rejects_missing_charge_and_breaks_ties_spatially` oraz `test_monitor_configuration_matches_replay_and_survives_checkpoint` w `packages/fullmag-py/tests/test_texture_live.py`.

Poza warunkami periodycznymi można wykluczyć parę przed obliczeniem
odległości, gdy leży poza oboma kwadratami opisanymi na bramkach
wokół poprzedniego i przewidywanego położenia. Górna granica promienia
uwzględnia największy wykryty rdzeń. Pary wewnątrz któregokolwiek
kwadratu przechodzą zwykły test odległości. Dla PBC zawsze sprawdzamy
obraz minimalny oraz niejednoznaczność przy połowie okresu. Sprawdza to
`test_prediction_gate_preserves_distant_candidate_and_seams`.

Na dużej nieperiodycznej siatce można przyspieszyć dział wodny, gdy
trójkąt ma jednoznacznie najbliższy znacznik i istnieje ścieżka od jego
rdzenia o ściśle rosnącej odległości od znacznika. Rdzenie mają niezmienne
przypisanie. Każdy punkt takiej ścieżki trafia do kolejki z własnym
minimalnym kluczem przed chwilą jego pobrania. Trójkąty nieobjęte dowodem
są nadal rozpatrywane w kolejności priorytetowej. Zdarzenia na granicy
obszarów potwierdzonych są wstawiane z pierwotnym kluczem odległości,
indeksu basenu i trójkąta. Bliskie remisy pozostają w zwykłej kolejce.
Przesunięcia obrazu oraz siatki periodyczne wymagają ogólnej procedury.
Przypisane trójkąty są grupowane stabilnie według indeksu basenu,
z zachowaniem rosnącego indeksu trójkąta. Pełne trójkąty wewnątrz
konturu wchodzą bez przycinania do tych samych całek momentów. Dla
większych zbiorów skończonych trójkątów przeciętych izokonturem
interpolacja krawędzi jest wykonywana tablicowo. Zachowana jest kolejność
podtrójkątów i skierowanych odcinków konturu. Małe zbiory oraz dane
nieskończone korzystają z procedury skalarnej.

---

(problem-ir)=
## 6. Mapowanie do `ProblemIR` i provenance

Włączenie analizy na istniejącym pliku `.zarr`/`.h5` lub włączenie nakładki subskrypcyjnej w Control Room jest operacją czystego postprocessingu i nie modyfikuje `ProblemIR`. Natomiast jawnie zadeklarowany przed uruchomieniem monitor `study.monitors.add_textures(...)` serializuje się jako wariant `OutputIR::TextureMonitor` wewnątrz `SamplingIR.outputs` (z pełną synchronizacją w `crates/fullmag-ir`, `crates/fullmag-plan` i `crates/fullmag-script-cst`), zachowując 100% zgodność wsteczną dla badań bez monitora tekstur:

```json
{
  "kind": "texture_monitor",
  "monitor_id": "track-skyrmion-pair",
  "name": "track_skyrmion_pair",
  "stage_id": "propagate",
  "object_id": "nanotrack",
  "support": {
    "plane": "xy",
    "slice_mode": "midplane",
    "slice_coordinate_m": null,
    "layer_index": null,
    "slab_thickness_m": null,
    "region_id": null,
    "mask_id": null,
    "roi_bounds_m": null
  },
  "every_s": 2.0e-11,
  "storage_policy": "replayable",
  "texture_family": "skyrmion",
  "analysis_device": "cpu",
  "config": {
    "min_abs_charge": 0.15
  }
}
```

| Element Python | Destynacja `ProblemIR` / artefaktu | Normalizacja i provenance |
|---|---|---|
| `TextureMonitor.name` | `study.sampling.outputs[].texture_monitor.name` | Przycięcie białych znaków, generacja stabilnego `monitor_id` |
| `TextureMonitor.object_id` | `study.sampling.outputs[].texture_monitor.object_id` | Weryfikacja istnienia obiektu magnetycznego w geometrii sceny |
| `TextureMonitor.plane` | `study.sampling.outputs[].texture_monitor.support.plane` | Zachowanie `"auto"` w `requested_plane` oraz rozwiązanej osi `(u, v, n)` w wyniku |
| `TextureMonitor.every_s` | `study.sampling.outputs[].texture_monitor.every_s` | Dodatni okres w sekundach SI, odseparowany od `LiveFieldCadence` |
| `TextureMonitor.storage_policy` | `study.sampling.outputs[].texture_monitor.storage_policy` | Wybór polityki buforowania `preview`, `tracks` lub `replayable` |
| `TextureMonitor.texture_family` | `study.sampling.outputs[].texture_monitor.texture_family` | Jawne zachowanie intencji `"auto"` oraz faktycznie rozpoznanych klas w `TextureDetectionV1` |
| `TextureMonitor.analysis_device` | `study.sampling.outputs[].texture_monitor.analysis_device` | Osobny zapis `requested` i `resolved` obok urządzenia solvera LLG |
| `TextureDetectionConfig.*`, `TextureTrackingConfig.*` | `postprocess_only:analysis.textures.*` | Zapis w manifeście `TextureResultV1`, `fullmag.magnetic_textures.v1` i `.fullmag-analysis.json` |

---

(round-trip-and-failure-semantics)=
## 7. Semantyka round-trip, `Requested intent`, `Resolved execution` i błędy

- **Requested intent:** eksport skryptu UI $\leftrightarrow$ Python $\leftrightarrow$ `ProblemIR` (`crates/fullmag-script-cst` oraz `outputs_monitors.py`) zachowuje bezstratnie `object_id`, `plane` (w tym `"auto"`), `every_s`, `storage_policy`, `texture_family` oraz żądane `analysis_device` bez mieszania z parametrami kamery lub palety kolorów.
- **Resolved execution:** każdy rekord `TextureResultV1` oraz nagłówek strumienia live zapisuje niezależnie rozwiązany tor solvera (`fdm_cpu`, `fdm_gpu`, `fem_cpu`, `fem_gpu`), precyzję (`double` / `single`), rozwiązaną bazę przekroju $(\mathbf{e}_u, \mathbf{e}_v, \mathbf{n})$, metodę cięcia (`fdm_4corner_plaquette` vs `fem_tet4_barycentric_p1`), rozwiązane urządzenie analizy (`analysis_device_resolved = "cpu"`) oraz wykaz ewentualnych pominiętych klatek lub przerwanych segmentów.
- **Validation errors:** nieistniejący `object_id`, `every_s <= 0`, `min_abs_charge <= 0` lub `> 1`, ujemny margines `ambiguity_margin_min`, obecność `NaN`/`Inf` w wektorach magnetyzacji, próba wyznaczenia prędkości na osi `assumed_1ps` albo przekazanie ścieżki z `..` kończą się błędem walidacji przed uruchomieniem lub kodem HTTP `400`/`422`.
- **Unsupported combinations:** wymuszenie `analysis_device="gpu"` w wersji v1 (brak cichego fallbacku na CPU — błąd `forced_gpu_analysis_unsupported_no_cpu_fallback`), podłączenie `TextureMonitor` do czysto bezczasowego etapu minimalizacji z żądaniem prędkości w $\mathrm{m\,s^{-1}}$, cięcie elementów FEM wyższego rzędu (`P2`) lub brył bez certyfikowanej triangulacji P1 oraz wyznaczanie pochylenia grubościowego $\mathbf{t}_{\mathrm{tilt}}$ na pojedynczej płaszczyźnie 2D (`nz == 1`) zwracają jawny stan `unsupported` / `unsupported_geometry`.

---

(discrete-realization)=
## 8. Realizacja dyskretna w czterech torach obliczeniowych

| Solver | Urządzenie | Status | Realizacja źródła pola, cięcia geometrycznego i śledzenia |
|---|---|---|---|
| **FDM** | **CPU** | `implemented_partial` | Istniejące śledzenie pojedynczego rdzenia `track_skyrmion` i `extract_vortex_core_state` w FP64; nowy potok wielordzeniowy buduje 2-trójkątowe płytki Berga–Lüschera wyłącznie dla komórek o 4 narożnikach wewnątrz `object_id`, szyje szwy PBC i wykonuje segmentację *watershed* oraz kojarzenie 1-do-1 na CPU FP64. |
| **FDM** | **GPU** | `implemented_partial` | Natywny solver CUDA FDM dostarcza zaakceptowane przekroje lub zapisane porcje Zarr na granicach harmonogramu `every_s` bez kopiowania całej objętości 3D na każdym kroku RK; analiza przekroju odbywa się w nadzorowanym procesie CPU FP64 bez cichego przełączania samego solvera GPU na CPU. |
| **FEM** | **CPU** | `implemented_partial` | Natywny solver MFEM CPU dostarcza pola węzłowe P1; moduł `support` przecina czworościany `Tet4` przypisane do `object_id` ze współczynnikami barycentrycznymi $\lambda_{\alpha\beta}$, deduplikuje krawędzie i buduje zorientowaną triangulację powierzchni zgodną z `compute_oriented_charge` (`0940`). |
| **FEM** | **GPU** | `implemented_partial` | Natywny solver MFEM/CUDA FP64 publikuje zaakceptowane stany z zachowaniem dokładnej mapy węzłów lokalnych; ekstrakcja przekroju `Tet4` P1 i śledzenie `TextureTracker` wykonują się na CPU FP64 z pełnym provenance urządzenia GPU źródła. |

---

(implementation-mapping)=
## 9. Mapa implementacji i modułów docelowych

- **Istniejące fundamenty w repozytorium:** `packages/fullmag-py/src/fullmag/analysis/skyrmion.py` (`track_skyrmion`), `vortex.py` (`extract_vortex_core_state`), `vortex_fit.py` (`track_vortex_core_subpixel`, `compute_orbit_metrics`), `crates/fullmag-api/src/analysis/topological_charge.rs` (`compute_oriented_charge`, `qualify_support_topology`) oraz warstwa `VortexCoreOverlayLayer.tsx`.
- **Pakiet Python `fullmag.analysis.textures`:** `models.py` (`TextureSourceV1`–`TextureResultV1`), `sources.py` (czytniki Zarr v2/v3, Zarr ZIP, HDF5 i bezstratny adapter `fullmag.skyrmion.v1`), `topology.py`, `detectors.py`, `morphology.py`, `segmentation.py`, `tracking.py`, `support.py`, `depth.py`, `periodic.py`, `events.py`, `pipeline.py`, `storage.py` oraz trwały proces strumieniowy `worker.py` (`run_texture_worker_stdio`).
- **Warstwa Rust (`OutputIR::TextureMonitor` i API v2):** `crates/fullmag-ir/src/texture_monitor.rs`, `crates/fullmag-plan`, `crates/fullmag-script-cst`, `crates/fullmag-runner/src/texture_monitor.rs` oraz `crates/fullmag-api` (`/v2/sessions/current/analysis/textures/subscriptions`, WebSocket `/v2/sessions/current/events/ws`, `/v2/analysis/textures/jobs`).
- **Warstwa Control Room:** nakładki żywe `TextureTracksLayer.tsx` (`viewport-3d`) i `FieldMapModule.tsx` (`fieldOverlayContent`) oraz karta `Core` w ósmym module core `apps/control-room/src/modules/analysis-magnetic-textures/` (`order: 58`), delegująca inspekcję klatek 2D/3D offline wyłącznie do `SpatialModeViewerPane`.

---

(validation)=
## 10. Strategia walidacji numerycznej i testów

1. **Syntetyczny atlas tekstur i transformacji orientacji (Zadania 01, 03):** weryfikacja znaków $(Q_i, W_i, P_i, C_i, \gamma_{\mathrm{hel},i})$ dla pola jednorodnego, pasa domenowego, vorteksu ($\pm P, \pm C$), antyvorteksu ($W = -1$), skyrmionu Néela i Blocha, antyskyrmionu, skyrmionium ($Q_i \approx 0$, dwa kontury) oraz bimeronu, wraz z testem odwrócenia $\mathbf{m} \mapsto -\mathbf{m}$ vs $\mathbf{n} \mapsto -\mathbf{n}$ i zbieżnością $2\times / 4\times$ (błąd środka $< 0.5$ komórki, błąd promienia $< 2\%$).
2. **Regresja dwóch przeciwbieżnych rdzeni (Zadanie 04):** dla $t = 0, 1, 2\,\mathrm{ns}$ i dwóch skyrmionów w $x_1 = 50, 60, 70\,\mathrm{nm}$ oraz $x_2 = 150, 140, 130\,\mathrm{nm}$ tracker musi zwrócić dwie odrębne trajektorie o prędkościach $+10\,\mathrm{m\,s^{-1}}$ i $-10\,\mathrm{m\,s^{-1}}$ niezależnie od permutacji detekcji wejściowych (podczas gdy jednotrajektoriowy `track_skyrmion` dawał stałe $100\,\mathrm{nm}$).
3. **Zgodność archiwalna FeGe `fullmag.skyrmion.v1` (Zadania 05, 08):** bezstratny odczyt `fig3_5.skyrmion.json` (151 próbek warstwy 15: $x(5\,\mathrm{ns}) \approx 463.7005\,\mathrm{nm}$, $x(15\,\mathrm{ns}) \approx 431.7653\,\mathrm{nm}$) oraz niezmienniczość przyczynowego potoku strumieniowego względem rozmiaru bloku.
4. **Przekroje FEM `Tet4` P1, tuby 3D i szwy PBC (Zadania 09, 10):** zgodność ładunku przekroju czworościennego z `compute_oriented_charge`, izolacja sąsiednich dysków po `object_id`, brak skoku pozycji przy przejściu rdzenia przez szew PBC wzdłuż $x$ i $xy$ oraz poprawne rozróżnienie zdarzeń `pair_creation`, `pair_annihilation`, `polarity_switch`, `edge_escape` i `ambiguous`.
5. **Status weryfikacji runtime:** testy jednostkowe Python/Rust/UI weryfikują algorytmy i kontrakty; uruchomienia w zarządzanym kontenerze Docker GPU oraz kwalifikacja przeglądarkowa pozostają oznaczone jako `NOT VERIFIED` w `docs/validation/magnetic-textures/README.md`.

---

(limitations)=
## 11. Ograniczenia

- Wznowienie sprawdza konfigurację, geometrię i identyfikatory wszystkich zapisanych klatek. Zmiana zapisanej klatki wymaga nowej analizy. Publikacja wyniku zachowuje poprzedni poprawny zapis, jeśli zastąpienie się nie powiedzie.
- Dane bez jawnego czasu fizycznego nie dostarczają prędkości w m/s. Wartości brakującego ładunku pozostają niedostępne. Korekta ręczna zachowuje detekcje i zapisuje historię; przy nakładających się śladach wymienia ich dalsze przypisania i przelicza prędkości. Zdarzenia objęte zmianą wymagają ponownej oceny.

- W wersji v1 obliczenia detekcji, segmentacji i śledzenia wykonują się wyłącznie na CPU FP64 (`analysis_device = "cpu"`); żądanie `analysis_device = "gpu"` jest jawnie odrzucane bez cichego fallbacku.
- Cięcie siatek niestrukturalnych jest zakwalifikowane na poziomie kontraktu dla elementów `Tet4` P1; elementy krzywoliniowe wyższego rzędu (`P2`) oraz automatyczna detekcja trójwymiarowych punktów Blocha wewnątrz objętości (poza przekrojami płaskimi) wymagają odrębnego kontraktu objętościowego.
- Rekonstrukcja mechanizmu przełączenia $V\text{–}AV$ wymaga kroku zapisu $\Delta t_s \le 2\text{–}5\,\mathrm{ps}$; przy rzadszym próbkowaniu algorytm raportuje `polarity_switch` bez potwierdzenia pośredniej pary.

---

(scientific-bibliography)=
## 12. Bibliografia naukowa

1. A. A. Thiele, *Steady-State Motion of Magnetic Domains*, Phys. Rev. Lett. **30**, 230 (1973), https://doi.org/10.1103/PhysRevLett.30.230
2. B. Berg, M. Lüscher, *Definition and statistical distributions of a topological number in the lattice O(3) $\sigma$-model*, Nucl. Phys. B **190**, 412 (1981), https://doi.org/10.1016/0550-3213(81)90568-X
3. H. W. Kuhn, *The Hungarian method for the assignment problem*, Nav. Res. Logist. Q. **2**, 83 (1955), https://doi.org/10.1002/nav.3800020109
4. B. Van Waeyenberge et al., *Magnetic vortex core reversal by excitation with short bursts of an alternating field*, Nature **444**, 461 (2006), https://doi.org/10.1038/nature05240
5. S. Gliga, Y. Liu, C. H. Marrows, *Multiple vortex-antivortex pair generation in magnetic nanodots*, Phys. Rev. B **81**, 094431 (2010), https://doi.org/10.1103/PhysRevB.81.094431
6. N. Nagaosa, Y. Tokura, *Topological properties and dynamics of magnetic skyrmions*, Nature Nanotechnol. **8**, 899 (2013), https://doi.org/10.1038/nnano.2013.243
7. N. Romming, A. Kubetzka, C. Hanneken, K. von Bergmann, R. Wiesendanger, *Field-Dependent Size and Shape of Single Magnetic Skyrmions*, Phys. Rev. Lett. **114**, 177203 (2015), https://doi.org/10.1103/PhysRevLett.114.177203
8. M. T. Birch et al., *Real-space imaging of confined magnetic skyrmion tubes*, Nature Commun. **11**, 1726 (2020), https://doi.org/10.1038/s41467-020-15474-8
9. D. Song et al., *Experimental observation of skyrmion dynamics in FeGe nanotracks*, Nature Commun. **15**, 5614 (2024), https://doi.org/10.1038/s41467-024-49976-6

---

(source-code-index)=
## 13. Indeks kodu źródłowego i kotwic kontraktowych

| Plik | Symbol / Kotwica | Odpowiedzialność | Status |
|---|---|---|---|
| `crates/fullmag-api/src/analysis/live_texture_input.rs` | `resolve_fdm_layer` | Wybór istniejącej warstwy FDM w trybie środkowym i przy jawnej współrzędnej | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/sources.py` | `_build_fdm_support_metadata` | Archiwalny wybór warstwy i fizycznego środka komórki | Zaimplementowane |
| `crates/fullmag-api/src/analysis/live_texture_input.rs` | `fdm_midplane_matches_archived_reader_for_even_and_odd_grids` | Regresja parzystych i nieparzystych siatek oraz jawnego wyboru | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/models.py` | `class TextureConfigV1` | Mapowanie i walidacja parametrów monitora oraz postprocessingu. | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/detectors.py` | `_qualify_core_candidates` | Progi i deterministyczny limit liczby basenów. | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/morphology.py` | `fit_vortex_core_subpixel` | Ważone dopasowanie i centroid zastępczy rdzenia wiru. | Zaimplementowane |
| `packages/fullmag-py/tests/test_texture_live.py` | `test_core_limit_rejects_missing_charge_and_breaks_ties_spatially` | Regresja limitu, braku ładunku i remisów. | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/skyrmion.py` | `track_skyrmion` | Referencyjny moment ładunku ze znakiem na pojedynczej warstwie FDM (`fullmag.skyrmion.v1`) | Istnieje |
| `packages/fullmag-py/src/fullmag/analysis/vortex.py` | `extract_vortex_core_state` | Ekstrakcja stanu pojedynczego rdzenia vorteksu `(x_m, y_m, P, C, r_core)` | Istnieje |
| `packages/fullmag-py/src/fullmag/analysis/vortex_fit.py` | `track_vortex_core_subpixel` | Subpikselowe dopasowanie lokalnego profilu rdzenia vorteksu | Istnieje |
| `crates/fullmag-api/src/analysis/topological_charge.rs` | `compute_oriented_charge` | Ścisłe sumowanie kątów bryłowych Berga–Lüschera na zorientowanej triangulacji | Istnieje |
| `crates/fullmag-api/src/analysis/topological_charge.rs` | `qualify_support_topology` | Kwalifikacja rozmaitości i orientacji krawędzi siatki przekroju | Istnieje |
| `apps/control-room/src/modules/viewport-3d/layers/VortexCoreOverlayLayer.tsx` | `VortexCoreOverlayLayer` | Wzorzec zarządzania cyklem życia geometrii nakładek rdzenia w R3F/Three.js | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/model/texture_monitor.py` | `class TextureMonitor` | Autoryzacja monitora `study.monitors.add_textures(...)` w Python DSL | Zaimplementowane |
| `crates/fullmag-ir/src/texture_monitor.rs` | `TextureMonitorIR` | Kanoniczna reprezentacja `OutputIR::TextureMonitor` w `ProblemIR` | Zaimplementowane |
| `crates/fullmag-runner/src/texture_monitor.rs` | `TextureMonitorObserver` | Obserwator zaakceptowanych kroków z politykami `preview`, `tracks` i `replayable` | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/detectors.py` | `detect_textures` | Wielordzeniowa detekcja znaków topologicznych $(Q, W, P, C, \gamma_{\mathrm{hel}})$ i morfologii | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/segmentation.py` | `_expand_proven_nonperiodic_watershed` | Przypisanie jednoznacznych ścieżek przed uruchomieniem kolejki priorytetowej. | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/morphology.py` | `_clip_mixed_triangles` | Wspólne przycinanie trójkątów na granicy rdzenia z zachowaniem kierunku konturu. | Zaimplementowane |
| `packages/fullmag-py/tests/test_texture_watershed_proof.py` | `test_certified_watershed_matches_priority_queue_on_ties_masks_and_disconnected_paths` | Porównanie z kolejką dla remisów, masek i rozłącznych składowych. | Zaimplementowane |
| `packages/fullmag-py/tests/test_texture_morphology_batch.py` | `test_batched_mixed_triangles_match_scalar_clipping_and_direction` | Porównanie wierzchołków i kierunku konturu z pojedynczym przycięciem. | Zaimplementowane |
| `packages/fullmag-py/tests/test_texture_tracking_gate_bounds.py` | `test_prediction_gate_preserves_distant_candidate_and_seams` | Kontrola przewidywanego położenia oraz niejednoznaczności na szwach. | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/segmentation.py` | `segment_texture_basins` | Segmentacja *watershed* ze śledzeniem obszaru nieprzypisanego i reszty $Q_{\mathrm{res}}$ | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/tracking.py` | `class TextureTracker` | Śledzenie wielordzeniowe 1-do-1 z bramkowaniem i marginesem niejednoznaczności $\Delta C_{\mathrm{amb}}$ | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/support.py` | `cut_fem_p1_plane` | Barycentryczne cięcie płaszczyznowe czworościanów FEM `Tet4` P1 po `object_id` | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/depth.py` | `link_depth_tubes` | Łączenie przekrojów grubościowych $z$ w tuby 3D (pochylenie, ugięcie, skręt) | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/periodic.py` | `class PeriodicDomain2D` | Szycie składowych na szwach PBC, obrazy okresowe i współrzędne rozwinięte | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/events.py` | `apply_event_assignment_override` | Audytowalna korekta powiązań w dzienniku zdarzeń topologicznych bez mutacji źródeł | Zaimplementowane |
| `apps/control-room/src/modules/viewport-3d/layers/TextureTracksLayer.tsx` | `TextureTracksLayer` | Żywa warstwa R3F instancjonowanych znaczników rdzeni i przyrostowych śladów 3D | Zaimplementowane |
| `apps/control-room/src/shared/domain/analysis/textureOverlay.ts` | `function buildTextureOverlayModel` | Transformacja przekrój $\leftrightarrow$ świat 3D/2D z przerwami na szwach PBC dla `SpatialModeViewerPane` | Zaimplementowane |
