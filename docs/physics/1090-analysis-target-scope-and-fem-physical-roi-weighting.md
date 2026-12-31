# Zakres Target, maski domen i fizyczne ROI z wagami elementów FEM w analizie trajektorii

- Status: kontrakt naukowy i numeryczny etapu 1D (Analyze Studio Target & FEM Physical ROI)
- Właściciele: Fullmag backend, FEM/FDM postprocessing i scientific validation
- Ostatnia aktualizacja: 2026-12-30
- Powiązane specyfikacje: `docs/specs/frontend-v2/36-analyze-studio.md` (§7), `docs/architecture/analyze-studio-masterplan.md` (§1D, §2)
- Powiązane noty: `docs/physics/0106-fem-mixed-prism-pyramid-shared-domain.md`, `docs/physics/0422-fdm-multilayer-material-membership.md`, `docs/physics/0832-fem-waveguide-nodal-ms-quadrature.md`

(analysis-target-roi-problem-statement)=
## 1. Problem fizyczny i numeryczny

Analiza widmowa, dyspersyjna i czasowo-częstotliwościowa trajektorii magnetyzacji
$\mathbf{m}(\mathbf{x}, t)$ zapisanych w archiwach Zarr musi wyodrębniać wybrany
obiekt magnetyczny (ferromagnetyk / warstwę), podregion materiału albo fizyczny
obszar zainteresowania (ROI) **przed** wyznaczeniem bazy poprzecznej, odjęciem
tła, transformatą Fouriera oraz ekstrakcją modów przestrzennych.

Dla dyskretyzacji strukturalnej (FDM i FDM Multilayer) komórki mają regularną
geometrię prostopadłościenną, a selekcja domeny i ROI redukuje się do binarnej
maski aktywnych komórek $M_{i_x,i_y,i_z} \in \{0,1\}$ stosowanej spójnie w
implementacjach Rust, natywnej C++ CPU oraz CUDA GPU.

Dla nieustrukturyzowanych siatek elementów skończonych (FEM, `fem_nodal`)
indeksowy prostopadłościan `roi_box` jest fizycznie pozbawiony sensu i musi
zostać jawnie odrzucony. Fizyczne ROI zadawane jest w metrach jako przedział
kartezjański $\mathcal{B} = [x_0, x_1] \times [y_0, y_1] \times [z_0, z_1]$
z jawnym układem współrzędnych (`coordinate_frame`). Elementy skończone
$K_e \in \mathcal{T}_h$ mogą mieć niejednorodne objętości, dzielić węzły na
granicach regionów i obiektów oraz zostać **przecięte** przez ściany ROI
$\partial\mathcal{B}$. Aby uśrednianie przestrzenne, widma Method 1 / Method 2,
STFT, ekstrakcja modów i dyspersja FEM zachowywały objętość fizyczną,
nieujemność oraz addytywność na granicach regionów i przy podziale ROI, każdy
węzeł $i$ otrzymuje skupioną wagę objętościową $w_i \ge 0$ całkowaną po
rzeczywistej części wspólnej $K_e \cap \mathcal{B}$ wyłącznie po elementach
należących do wybranej domeny docelowej $\mathcal{T}_{\mathrm{dom}}$.

### Macierz wsparcia i kwalifikacji realizacji

| Solver | Urządzenie | Status | Uwagi dotyczące realizacji i kwalifikacji |
|---|---|---|---|
| FDM | CPU | `documented` | Binarna maska `active_mask` i przecięcie z `roi_box` / `z_range` / `physical_roi_m` w Rust Rayon oraz natywnym C++ OpenMP/MKL (`fullmag_pp_temporal_fft`, `fullmag_pp_dispersion`). Wymaga dowodu testów w zarządzanym kontenerze. |
| FDM | GPU | `documented` | Binarna maska `active_mask` w natywnym CUDA cuFFT (`postprocess_cuda.cu`: `cuda_run_temporal_fft`, `cuda_run_dispersion`). Wymuszone GPU bez CUDA lub przy przekroczeniu VRAM zwraca jawny błąd bez fallbacku CPU. |
| FEM | CPU | `documented` | Filtracja przed obliczeniem po podsiatce $\mathcal{T}_{\mathrm{dom}}$ i przycinaniu 3D $K_e \cap \mathcal{B}$ dla `Tet4`, `Prism6`, `Pyramid5`, `Hex8`; ważone FFT Method 1/2, STFT, baza poprzeczna, binarny eksport `fem-mode` (`FMVP v5`) oraz ważona dyspersja `fullmag_pp_fem_dispersion`. |
| FEM | GPU | `unsupported` | Dyspersja FEM `fullmag_pp_fem_dispersion` obsługuje ważony cuBLAS `ZGEMM` na CUDA GPU, jednak ważona czasowa transformata FFT (`temporal_fft`) z ciągłymi wagami węzłowymi $w_i$ nie ma jeszcze jądra CUDA — wymuszenie `compute_device = "gpu"` na ważonym FFT FEM zwraca jawny błąd `gpu_unsupported_for_operation` (brak cichego fallbacku CPU). |

Pochodzenie symulacji (`simulation_provenance`: FDM CPU, FDM GPU, FEM CPU, FEM GPU)
oraz pochodzenie wykonania analizy (`compute_telemetry`: `requested_device`,
`resolved_device`, `executed_mode`, `precision`) są rejestrowane jako dwa
niezależne rekordy.

(analysis-target-roi-governing-equations)=
## 2. Równania rządzące

### 2.1. Maska aktywna FDM i fizyczne ROI w metrach

Dla regularnej siatki FDM o początku $\mathbf{x}_0 \in \mathbb{R}^3$,
krokach przestrzennych $(d_x, d_y, d_z)$ oraz wymiarach $(N_x, N_y, N_z)$
środek komórki $(i_x, i_y, i_z)$ ma współrzędne:

```{math}
:label: eq-target-fdm-mask
\mathbf{c}_{i_x,i_y,i_z} = \mathbf{x}_0 + \begin{pmatrix}(i_x + \tfrac{1}{2})d_x \\ (i_y + \tfrac{1}{2})d_y \\ (i_z + \tfrac{1}{2})d_z\end{pmatrix},
\qquad
M_{i_x,i_y,i_z} = \mathbb{1}_{\Omega_{\mathrm{dom}}}(i_x, i_y, i_z)\,
\mathbb{1}_{\mathcal{B}_{\mathrm{idx}}}(i_x, i_y, i_z)\,
\mathbb{1}_{\mathcal{B}}(\mathbf{c}_{i_x,i_y,i_z}) \in \{0, 1\}.
```

Indeksowanie liniowe w plikach `domains/region_membership` oraz
`domains/active_mask` stosuje porządek z-major $(i_z N_y + i_y) N_x + i_x$
niezależnie od kolejności osi źródłowej tablicy trajektorii. Jeżeli
$\sum_{i_x,i_y,i_z} M_{i_x,i_y,i_z} = 0$, żądanie kończy się błędem pustej maski.

### 2.2. Podsiatka domeny FEM i konserwacja na współdzielonych węzłach granicznych

Niech $\mathcal{T}_h = \{K_e\}_{e=1}^{N_e}$ będzie konforemną siatką FEM
o węzłach $\{\mathbf{r}_i\}_{i=0}^{N_v-1}$ i ciągłych funkcjach kształtu
Lagrange'a $\phi_i$ spełniających rozkład jedności $\sum_{a \in K_e} \phi_a(\mathbf{x}) = 1$.
Dla wybranej domeny docelowej $\Omega_{\mathrm{dom}}$ (cała domena magnetyczna,
konkretny ferromagnetyk `object_id` lub region `(object_id, region_id)`)
wyznaczamy zbiór elementów $\mathcal{T}_{\mathrm{dom}} \subseteq \mathcal{T}_h$
wykluczający elementy powietrza (`air`) oraz materiały niemagnetyczne.
Dla dowolnych dwóch rozłącznych wnętrzowo poddomen $\Omega_A, \Omega_B$ dzielących
węzły graniczne na $\Gamma_{AB} = \partial\Omega_A \cap \partial\Omega_B$ wagi
węzłowe są sumowane wyłącznie po elementach danej poddomeny, co gwarantuje
ścisłą addytywność bez podwójnego zliczania:

```{math}
:label: eq-target-fem-submesh
w_i(\Omega_A) + w_i(\Omega_B) = w_i(\Omega_A \cup \Omega_B),
\qquad \forall\, i \in \{0, \dots, N_v - 1\}.
```

### 2.3. Przycinanie przecinanych elementów FEM przez fizyczne ROI $\mathcal{B}$

Niech $\mathcal{B} = [x_0, x_1] \times [y_0, y_1] \times [z_0, z_1]$ będzie
fizycznym prostopadłościanem ROI w metrach ($x_0 < x_1$, $y_0 < y_1$, $z_0 < z_1$).
Każdy element $K_e \in \mathcal{T}_{\mathrm{dom}}$ rozkładamy na nieprzekrywające
się sympleksy pomocnicze (1 czworościan dla `Tet4`, 4 symetryczne czworościany
wokół środka podstawy dla `Pyramid5`, 14 symetrycznych czworościanów dla `Prism6`,
24 symetryczne czworościany dla `Hex8`). Każdy sympleks przycinany jest dokładnie
sześcioma półprzestrzeniami ścian $\mathcal{B}$, a wynikowy wypukły wielościan
$P = T_m \cap \mathcal{B}$ jest triangulowany na rozłączne pod-czworościany
$\{S_q\}$. Skupiona waga objętościowa węzła $i$ oraz waga znormalizowana
$\tilde{w}_i$ wynoszą:

```{math}
:label: eq-target-fem-clipped-weight
w_i = \sum_{K_e \in \mathcal{T}_{\mathrm{dom}}} \sum_{S_q \subset K_e \cap \mathcal{B}}
\int_{S_q} \phi_i(\mathbf{x})\,dV,
\qquad
W = \sum_{i=0}^{N_v-1} w_i = \operatorname{Vol}(\Omega_{\mathrm{dom}} \cap \mathcal{B}),
\qquad
\tilde{w}_i = \frac{w_i}{W}.
```

Dla liniowego elementu czworościennego `Tet4` funkcje barycentryczne $\phi_a(\mathbf{x})$
są afiniczne na $K_e$, więc jednopunktowa kwadratura w środku ciężkości każdego
przyciętego pod-czworościanu $S_q = (\mathbf{q}_0, \mathbf{q}_1, \mathbf{q}_2, \mathbf{q}_3)$
jest **analitycznie dokładna**:

```{math}
:label: eq-target-fem-tet4-exact
\int_{S_q} \phi_a(\mathbf{x})\,dV = |S_q|\,\phi_a(\bar{\mathbf{x}}_{S_q}),
\qquad
\bar{\mathbf{x}}_{S_q} = \frac{1}{4}\sum_{r=0}^{3} \mathbf{q}_r.
```

Dla elementów `Prism6`, `Pyramid5` i `Hex8` na przyciętych pod-czworościanach
$S_q$ stosowana jest dodatniowagowa kwadratura rzędu 3 (8-punktowa kwadratura
Duffy'ego / Gaussa-Jacobiego z zachowaniem mapowania współrzędnych referencyjnych
$\hat{\boldsymbol{\xi}}$), co zapewnia $w_i \ge 0$ oraz dokładne zachowanie
objętości $\sum_{a \in K_e} w_{e,a}^{(\mathcal{B})} = \operatorname{Vol}(K_e \cap \mathcal{B})$
dla wszystkich czterech typów elementów. Elementy całkowicie zawarte w
$\mathcal{B}$ wykorzystują szybką ścieżkę nieprzycinaną zgodną z istniejącymi
wagami w `hysteresis.rs`. Węzły o zerowej wadze ($w_i = 0$ lub $w_i / W \le 10^{-15}$)
są odrzucane przed wszelkimi obliczeniami czasowymi, a zbiór aktywnych DOF
wynosi $\mathcal{I}_{\mathrm{active}} = \{i : w_i > 0\}$.

### 2.4. Ważona baza poprzeczna, widma FFT Method 1/2 oraz dyspersja FEM

Przy ujednoliceniu notacji przez $\tilde{w}_i$ (dla FDM $\tilde{w}_i = M_i / N_{\mathrm{active}}$;
dla FEM $\tilde{w}_i = w_i / W$) wektor równowagi $\hat{\mathbf{m}}_0$ oraz
ortonormalna baza poprzeczna $(\hat{\mathbf{e}}_1, \hat{\mathbf{e}}_2)$ wyznaczane
są wyłącznie po $\mathcal{I}_{\mathrm{active}}$:

```{math}
:label: eq-target-weighted-transverse-basis
\bar{\mathbf{m}}_0 = \sum_{i \in \mathcal{I}_{\mathrm{active}}} \tilde{w}_i\,\mathbf{m}_i(t_0),
\qquad
\hat{\mathbf{m}}_0 = \frac{\bar{\mathbf{m}}_0}{\lVert\bar{\mathbf{m}}_0\rVert_2},
\qquad
\hat{\mathbf{e}}_1 \perp \hat{\mathbf{m}}_0,
\qquad
\hat{\mathbf{e}}_2 = \hat{\mathbf{m}}_0 \times \hat{\mathbf{e}}_1.
```

Wspólny dla całego wyniku wektor `m0_dir` ustala orientację bazy. Wektor
odniesienia to dodatnia oś $z$ dla $|\hat{m}_{0,z}| < 0.9$ i dodatnia
oś $x$ w pozostałych przypadkach. Normalizacja iloczynu wektorowego
wektora odniesienia i $\hat{\mathbf{m}}_0$ daje $\hat{\mathbf e}_1$.
Dla współczynników zespolonych obu kanałów pole w układzie laboratoryjnym
wynosi $a_1\hat{\mathbf e}_1+a_2\hat{\mathbf e}_2$. Przekrój zawierający
tylko jeden kanał przedstawia wyłącznie jego wkład z zachowaniem fazy.
Kanały kartezjańskie nie wymagają obrotu. Bez poprawnego `m0_dir`
nie można odtworzyć kierunku kanałów poprzecznych.

Dla Method 1 (koherentnej średniej przestrzennej) wyznaczany jest ważony ślad
$\bar{m}_c(t)$, natomiast dla Method 2 (niekoherentnej mocy przestrzennej)
transformata czasowa obliczana jest osobno na każdym aktywnym węźle/komórce
$i \in \mathcal{I}_{\mathrm{active}}$, a gęstość mocy PSD i widmo amplitudowe
ważone są przez $\tilde{w}_i$:

```{math}
:label: eq-target-weighted-fft
\bar{m}_c(t) = \sum_{i \in \mathcal{I}_{\mathrm{active}}} \tilde{w}_i\,m_{i,c}(t),
\qquad
S_{\mathrm{PSD}}^{(2)}(f_k) = \sum_{i \in \mathcal{I}_{\mathrm{active}}} \tilde{w}_i\,S_i(f_k),
\qquad
A^{(2)}(f_k) = \sqrt{\sum_{i \in \mathcal{I}_{\mathrm{active}}} \tilde{w}_i\,A_i^2(f_k)}.
```

Dla nieustrukturyzowanej dyspersji fal spinowych FEM te same znormalizowane wagi
węzłowe $\tilde{w}_i$ zasilają bezpośrednio operator projekcji fazowej:

```{math}
:label: eq-target-fem-dispersion-weighted
S_{\mathrm{FEM}}(f_k, \mathbf{k}) = \sum_{c} \left\lvert
\sum_{i \in \mathcal{I}_{\mathrm{active}}} \tilde{w}_i\,
e^{-i\mathbf{k}\cdot\mathbf{r}_i}\,\tilde{m}_{i,c}(f_k)
\right\rvert^2.
```

### 2.5. Pojedyncza składowa fali na siatce FDM

Punkt pełnej mapy wyznacza liczbę falową wraz ze znakiem oraz częstotliwość.
Widmo mocy nie zawiera fazy. Z oryginalnej trajektorii obliczamy zespolone
pole czasowe $U_{j,c}$ z tą samą obróbką czasu i znakiem wykładnika
$-2\pi \mathrm{i} f_k t$. Dla każdej składowej i grupy aktywnych komórek
wyznaczamy rzut ortogonalny na jedną falę biegnącą.

```{math}
:label: eq-target-fdm-single-k
A_{G,c}(\mathbf{q}, f_k) =
\frac{1}{\lvert G\rvert}\sum_{j\in G} U_{j,c}(f_k)
 \exp(+\mathrm{i}\mathbf{q}\cdot\mathbf{r}_j),
\qquad
U^{\mathrm{iso}}_{j,c}(\mathbf{q},f_k)=
A_{G,c}(\mathbf{q},f_k)\exp(-\mathrm{i}\mathbf{q}\cdot\mathbf{r}_j).
```

Znak odpowiada maksimum dla dodatniego k na mapie fali
$\cos(\mathbf{q}\cdot\mathbf{r}_j-2\pi f_k t)$. Początek współrzędnych
znosi się w iloczynie. Wzdłuż X lub Y rzut zachowuje profil każdej linii
poprzecznej i warstwy. Na mapie dwóch osi k oraz dla ukośnego kierunku
rzut obejmuje osobno każdą płaszczyznę XY. Puste grupy i komórki poza
maską wnoszą zero. Wybór dominującej składowej oraz zespolone uśrednienie
po grubości dla widoku 2D następują po projekcji.

Przestrzenne okno mapy służy wykrywaniu pików. Rzut stosuje jednakowe
wagi aktywnych próbek, dzięki czemu dla pełnej prostokątnej siatki różne
harmoniczne bazowej DFT są ortogonalne. Maska, skończona długość i punkty
pomiędzy harmonicznymi mogą powodować przeciek. Dopełnienie zerami zagęszcza
próbkowanie widma. Rzut nie rozróżnia gałęzi zdegenerowanych w tym samym
punkcie. Dla kierunku ukośnego liczymy rzut na wskazany wektor, podczas gdy
mapa interpoluje przekrój. Widmo złożone do strefy Brillouina łączy różne k.

(analysis-target-roi-symbols-and-si-units)=
## 3. Symbole i jednostki SI

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $\mathbf{x}_0$ | Dolny narożnik siatki FDM w układzie świata | $\mathrm{m}$ |
| $d_x$ | Krok przestrzenny siatki FDM wzdłuż osi $x$ | $\mathrm{m}$ |
| $d_y$ | Krok przestrzenny siatki FDM wzdłuż osi $y$ | $\mathrm{m}$ |
| $d_z$ | Krok przestrzenny siatki FDM wzdłuż osi $z$ | $\mathrm{m}$ |
| $i_x$ | Indeks komórki FDM wzdłuż osi $x$ | $1$ |
| $i_y$ | Indeks komórki FDM wzdłuż osi $y$ | $1$ |
| $i_z$ | Indeks komórki FDM wzdłuż osi $z$ | $1$ |
| $\mathbf{c}_{i_x,i_y,i_z}$ | Współrzędne fizyczne środka komórki FDM | $\mathrm{m}$ |
| $M_{i_x,i_y,i_z}$ | Binarna maska aktywności komórki FDM | $1$ |
| $\mathbb{1}_{\Omega_{\mathrm{dom}}}$ | Funkcja charakterystyczna domeny magnetycznej lub regionu | $1$ |
| $\mathbb{1}_{\mathcal{B}_{\mathrm{idx}}}$ | Funkcja charakterystyczna indeksowego wycinka `roi_box` i `z_range` | $1$ |
| $\mathbb{1}_{\mathcal{B}}$ | Funkcja charakterystyczna fizycznego prostopadłościanu ROI | $1$ |
| $\mathcal{B}$ | Fizyczny prostopadłościan ROI $[x_0,x_1]\times[y_0,y_1]\times[z_0,z_1]$ | $\mathrm{m^3}$ |
| $\Omega_{\mathrm{dom}}$ | Wybrana domena magnetyczna, ferromagnetyk lub region | $\mathrm{m^3}$ |
| $\Omega_A$ | Pierwsza poddomena magnetyczna przy granicy regionów | $\mathrm{m^3}$ |
| $\Omega_B$ | Druga poddomena magnetyczna przy granicy regionów | $\mathrm{m^3}$ |
| $\mathcal{T}_{\mathrm{dom}}$ | Zbiór elementów skończonych należących do $\Omega_{\mathrm{dom}}$ | $1$ |
| $K_e$ | Element skończony siatki FEM (`Tet4`, `Prism6`, `Pyramid5`, `Hex8`) | $\mathrm{m^3}$ |
| $S_q$ | Przycięty pod-czworościan z rozkładu $K_e \cap \mathcal{B}$ | $\mathrm{m^3}$ |
| $|S_q|$ | Objętość pod-czworościanu $S_q$ | $\mathrm{m^3}$ |
| $\mathbf{q}_r$ | Wierzchołek pod-czworościanu $S_q$ ($r \in \{0,1,2,3\}$) | $\mathrm{m}$ |
| $\bar{\mathbf{x}}_{S_q}$ | Środek ciężkości pod-czworościanu $S_q$ | $\mathrm{m}$ |
| $\phi_i$ | Funkcja kształtu Lagrange'a węzła $i$ (lub lokalna $\phi_a$) | $1$ |
| $\phi_a$ | Lokalna funkcja barycentryczna wierzchołka $a$ elementu `Tet4` | $1$ |
| $w_i$ | Skupiona waga objętościowa węzła $i$ w $\Omega_{\mathrm{dom}} \cap \mathcal{B}$ | $\mathrm{m^3}$ |
| $W$ | Całkowita objętość efektywna $\operatorname{Vol}(\Omega_{\mathrm{dom}} \cap \mathcal{B})$ | $\mathrm{m^3}$ |
| $\tilde{w}_i$ | Znormalizowana bezwymiarowa waga węzła lub komórki ($\sum \tilde{w}_i = 1$) | $1$ |
| $N_v$ | Całkowita liczba węzłów kanonicznych siatki FEM | $1$ |
| $i$ | Indeks węzła FEM lub komórki FDM | $1$ |
| $\mathcal{I}_{\mathrm{active}}$ | Zbiór aktywnych indeksów DOF o dodatniej wadze | $1$ |
| $\mathbf{m}_i$ | Zredukowany wektor magnetyzacji w węźle/komórce $i$ | $1$ |
| $t_0$ | Chwila początkowa okna czasowego analizy | $\mathrm{s}$ |
| $t$ | Czas fizyczny próbki trajektorii | $\mathrm{s}$ |
| $\bar{\mathbf{m}}_0$ | Ważona średnia magnetyzacja początkowa | $1$ |
| $\hat{\mathbf{m}}_0$ | Jednostkowy wektor równowagi w wybranym Target | $1$ |
| $\hat{\mathbf{e}}_1$ | Pierwszy wersor styczny bazy poprzecznej | $1$ |
| $\hat{\mathbf{e}}_2$ | Drugi wersor styczny bazy poprzecznej | $1$ |
| $\bar{m}_c$ | Ważona średnia przestrzenna składowej $c$ magnetyzacji | $1$ |
| $m_{i,c}$ | Składowa $c$ magnetyzacji w węźle/komórce $i$ | $1$ |
| $f_k$ | Częstotliwość prążka widma $k$ | $\mathrm{Hz}$ |
| $S_{\mathrm{PSD}}^{(2)}$ | Ważona niekoherentna gęstość widmowa mocy | $\mathrm{Hz^{-1}}$ |
| $S_i$ | Lokalna jednostronna gęstość widmowa mocy w węźle/komórce $i$ | $\mathrm{Hz^{-1}}$ |
| $A^{(2)}$ | Ważone niekoherentne widmo amplitudowe | $1$ |
| $A_i$ | Lokalne widmo amplitudowe w węźle/komórce $i$ | $1$ |
| $\mathbf{k}$ | Wektor falowy w dyspersji FEM | $\mathrm{rad\,m^{-1}}$ |
| $\mathbf{r}_i$ | Położenie kartezjańskie węzła FEM $i$ | $\mathrm{m}$ |
| $\tilde{m}_{i,c}$ | Zespolone widmo czasowe składowej $c$ w węźle $i$ | $1$ |
| $S_{\mathrm{FEM}}$ | Ważone natężenie dyspersji fal spinowych FEM | $1$ |
| $c$ | Indeks składowej magnetyzacji | $1$ |
| $\mathbf{q}$ | Wybrany wektor falowy w płaszczyźnie siatki | $\mathrm{rad\,m^{-1}}$ |
| $j$ | Indeks aktywnej komórki | $1$ |
| $\mathbf{r}_j$ | Położenie komórki na efektywnej siatce FDM | $\mathrm{m}$ |
| $G$ | Niepusta grupa aktywnych komórek jednej linii lub płaszczyzny | $1$ |
| $\lvert G\rvert$ | Liczba aktywnych komórek w grupie | $1$ |
| $\mathrm{i}$ | Jednostka urojona | $1$ |
| $U_{j,c}$ | Zespolona składowa czasowa przed rzutem | $1$ |
| $A_{G,c}$ | Zespolona amplituda wybranej fali w grupie | $1$ |
| $U^{\mathrm{iso}}_{j,c}$ | Zespolone pole wybranej składowej po rekonstrukcji | $1$ |

(analysis-target-roi-assumptions-and-validity)=
## 4. Założenia, przybliżenia i zakres ważności

1. **Geometria liniowa elementów przy przycinaniu ROI**: algorytm przycinania
   wielościanów zakłada proste krawędzie sympleksów w przestrzeni fizycznej.
   Dla zakrzywionej geometrii $P_2$ (`quadratic_geometry`) przycięcie wykonywane
   jest na wierzchołkach liniowych $P_1$ (błąd objętości rzędu $\mathcal{O}(h^2)$
   wyłącznie na granicy zakrzywionej).
2. **Wagi geometryczne vs momentowe ($M_s$)**: samodzielne archiwum `fem_mesh.json`
   nie zawsze zawiera dyskretne pole $M_s$ per element. Reguła
   `fem_p1_lumped_volume_clipped` stosuje czyste wagi objętościowe $w_i$ w
   $\mathrm{m^3}$, co jest równoważne ważeniu momentem magnetycznym wewnątrz
   jednorodnego obiektu lub regionu o stałym $M_s$. Dla wielomateriałowych
   domen o różnym $M_s$ wynik jawnie raportuje `weighting_rule = "fem_p1_lumped_volume_clipped"`.
3. **Styk miary zerowej**: jeżeli prostopadłościan $\mathcal{B}$ dotyka elementu
   wyłącznie wzdłuż płaszczyzny, krawędzi lub wierzchołka ($\operatorname{Vol}(K_e \cap \mathcal{B}) = 0$),
   wkład elementu wynosi ściśle $0$.
4. **Jednorodność próbkowania czasowego**: transformaty FFT i STFT wymagają
   ściśle rosnącej, równomiernej osi czasu ($\le 0.1\%$ odchylenia kroku).

(analysis-target-roi-python-api)=
## 5. Publiczne API i przykład stage-first

Zapis metadanych domen (`target_domains.json` + tablice `domains/`) jest
uruchamiany automatycznie podczas zapisu etapu Zarr zdefiniowanego w stage-first
Python DSL (`fm.study(...)` + `study.stages.add_dynamics(...)`). Wybór zakresu
Target w analizie sterowany jest przez kontrakt `AnalysisTargetScope` w API v2.

| Parametr | Typ | Domyślna | Jednostka SI | Walidacja | Znaczenie | Wsparcie backendów | Mapowanie ProblemIR / API |
|---|---|---|---|---|---|---|---|
| `target_scope.kind` | `AnalysisTargetKind` | `entire_magnetic_domain` (lub `all_recorded_samples` w archiwum legacy) | $1$ | jedna z 5 kanonicznych wartości enum | Rodzaj wybranej domeny analizy | FDM CPU/GPU, FEM CPU (`all_recorded_samples` też bez siatki) | `TrajectoryPipelineSpec.target_scope.kind` |
| `target_scope.object_id` | `str \| None` | `None` | $1$ | wymagane dla `ferromagnet` i `region`; musi istnieć w katalogu | Niezmienny identyfikator obiektu magnetycznego | FDM CPU/GPU, FEM CPU | `ProblemIR.magnets[].object_id` / `TrajectoryPipelineSpec.target_scope.object_id` |
| `target_scope.region_id` | `str \| None` | `None` | $1$ | wymagane dla `region`; musi należeć do `object_id` | Niezmienny identyfikator podregionu obiektu | FDM CPU/GPU, FEM CPU | `ProblemIR.object_regions[].region_id` / `TrajectoryPipelineSpec.target_scope.region_id` |
| `target_scope.physical_roi_m.min_m` | `[float, float, float]` | `None` | $\mathrm{m}$ | skończone; ściśle mniejsze od `max_m` w każdej osi | Dolny narożnik fizycznego ROI | FDM CPU/GPU (z `origin_m`), FEM CPU | `TrajectoryPipelineSpec.target_scope.physical_roi_m.min_m` |
| `target_scope.physical_roi_m.max_m` | `[float, float, float]` | `None` | $\mathrm{m}$ | skończone; ściśle większe od `min_m` w każdej osi | Górny narożnik fizycznego ROI | FDM CPU/GPU (z `origin_m`), FEM CPU | `TrajectoryPipelineSpec.target_scope.physical_roi_m.max_m` |
| `target_scope.coordinate_frame` | `TargetCoordinateFrame` | `world_cartesian_m` | $1$ | `world_cartesian_m` lub `object_local_m` z poprawnym `reference_object_id` | Układ odniesienia współrzędnych fizycznego ROI | FDM CPU/GPU, FEM CPU | `TrajectoryPipelineSpec.target_scope.coordinate_frame` |
| `target_scope.topology_fingerprint` | `str \| None` | `None` | $1$ | wymagane dla `custom_selection`; fail-closed przy niezgodności | Odcisk SHA-256 topologii siatki lub maski domen | FDM CPU/GPU, FEM CPU | `TrajectoryPipelineSpec.target_scope.topology_fingerprint` |
| `target_scope.weight_rule` | `TargetWeightRule` | `auto` | $1$ | musi być zgodne z dyskretyzacją (`fdm` vs `fem_nodal`) | Jawna reguła ważenia DOF podczas redukcji widmowej | FDM CPU/GPU (`fdm_uniform_active_mask`), FEM CPU (`fem_p1_lumped_volume_clipped`) | `TrajectoryPipelineSpec.target_scope.weight_rule` |

```python
# %%
import fullmag as fm

study = fm.study(
    name="two_layer_target_ringdown",
    engine="fdm",
    device="cpu",
    mode="single_grid",
)

# %%
free_layer = study.add_ferromagnet(
    name="Free Layer",
    geometry=fm.Box(size=(40e-9, 40e-9, 5e-9), center=(0.0, 0.0, 2.5e-9)),
    material=fm.Material(ms=8.0e5, a_ex=1.3e-11, alpha=0.01),
    initial_magnetization=(1.0, 0.0, 0.0),
)
pinned_layer = study.add_ferromagnet(
    name="Pinned Layer",
    geometry=fm.Box(size=(40e-9, 40e-9, 5e-9), center=(0.0, 0.0, 7.5e-9)),
    material=fm.Material(ms=1.0e6, a_ex=1.5e-11, alpha=0.01),
    initial_magnetization=(0.0, 1.0, 0.0),
)
study.grid.set_cell_size(5e-9, 5e-9, 5e-9)

# %%
study.stages.add_dynamics(
    stage_id="ringdown",
    duration_s=1.0e-9,
    autosave=fm.StageAutosave(
        target="ringdown",
        format="zarr",
        fields=[fm.FieldAutosave(quantity="m", every_seconds=2.0e-12)],
    ),
)
```

(analysis-target-roi-problem-ir)=
## 6. Mapowanie ProblemIR i metadane archiwum Zarr

Zapis etapu Zarr (`ZarrAutosaveWriter`) materializuje w katalogu etapu
`target_domains.json` (`schema_version = "fullmag.zarr_target_domains.v1"`)
wyprowadzony bezpośrednio z `ProblemIR` (`magnets[].object_id`,
`object_regions[].region_id`) oraz `ExecutionPlanIR` (`FdmPlanIR`,
`FdmMultilayerPlanIR`, `FemPlanIR`):

| Pole wejściowe / IR | Pole docelowe w Zarr / API v2 | Normalizacja |
|---|---|---|
| `ProblemIR.magnets[].object_id` | `target_domains.json:objects[].object_id`, `TrajectoryTargetCatalog.objects[].object_id` | Kanoniczne niezmienne ID (nazwa `name` wyłącznie prezentacyjna) |
| `ProblemIR.object_regions[].region_id` | `target_domains.json:regions[].region_id`, `TrajectoryTargetCatalog.regions[].region_id` | Zawsze powiązane z właścicielem `object_id` |
| `FdmPlanIR.grid_certificate.grid_fingerprint` | `target_domains.json:topology_fingerprint` | 64-znakowy SHA-256 hex |
| `FdmPlanIR.region_mask` + `active_mask` | `domains/region_membership` (`[nz,ny,nx]`, `<u4`), `domains/active_mask` (`[nz,ny,nx]`, `|u1`) | `0xFFFFFFFF` = komórka nieaktywna/powietrze (zgodne z `FMRM v2`) |
| `FdmMultilayerPlanIR.layers[]` | `target_domains.json:layers[]` + `domains/layers/<layer_id>/{region_membership,active_mask}` | Zachowanie natywnego `value_offset`, `value_count`, `native_grid`, `native_origin_m` |
| `FemPlanIR` (`fem_mesh.json`, `mesh_parts`, `object_segments`) | `target_domains.json` (`discretization = "fem"`) + `fem_mesh.json` | Odcisk `fem_mesh_topology_fingerprint` (v3); brak identyfikacji z samego numeru markera |

(analysis-target-roi-round-trip-and-failure-semantics)=
## 7. Round-trip, provenance i semantyka błędów

- **Requested intent vs resolved execution**: żądanie `TrajectoryPipelineSpec`
  zachowuje `target_scope` oraz `compute_device` (`auto`, `gpu`, `cpu`) jako
  **requested intent**; odpowiedź `TrajectoryPostprocessResult` zapisuje w
  `resolved_target` faktyczną liczność aktywnych DOF, liczbę przeciętych i
  przyciętych elementów FEM, efektywną objętość $\mathrm{m^3}$, regułę wag oraz
  odcisk `mask_sha256`, a w `compute_telemetry` osobno `requested_device`,
  `resolved_device` i `executed_mode` jako **resolved execution** (obok
  niezależnego `simulation_provenance`). Wartość `auto` nigdy nie znika z provenance.
- **Validation errors (fail-closed)**:
  - Indeksowe `roi_box` dla `fem_nodal` $\rightarrow$ `400 fem_index_roi_unsupported`.
  - `z_range`, `roi_crop_absorber`, `downsample_shape` lub przestrzenne `strides != [1,1,1]` dla `fem_nodal` $\rightarrow$ `400 fem_regular_grid_option_unsupported`.
  - Brak `fem_mesh.json` dla zakresu wymagającego geometrii FEM $\rightarrow$ `409 fem_mesh_missing`.
  - Niezgodny `topology_fingerprint` $\rightarrow$ `409 topology_fingerprint_mismatch`.
  - Puste przecięcie maski ($N_{\mathrm{active}} = 0$ lub $W = 0$) $\rightarrow$ `400 empty_target_mask` (nigdy ciche rozszerzenie na całą domenę).
  - Niepoprawne granice lub układ `physical_roi_m` $\rightarrow$ `400 invalid_physical_roi` / `400 coordinate_frame_mismatch`.
  - Żądanie obiektu/regionu w starszym archiwum bez mapy domen $\rightarrow$ `409 target_domain_map_missing` (starsze archiwum dopuszcza jawne `all_recorded_samples`).
- **Unsupported combinations**:
  - Wymuszone `compute_device = "gpu"` bez dostępnego CUDA (`503 cuda_unavailable`), przy przekroczeniu VRAM (`507 gpu_vram_exceeded`) albo dla operacji bez implementacji GPU (STFT, CoreTracking, ważone FFT FEM: `422 gpu_unsupported_for_operation`) — brak cichego fallbacku CPU.
  - Reguła wag `fdm_uniform_active_mask` na `fem_nodal` lub `fem_p1_lumped_volume_clipped` na `fdm` $\rightarrow$ `400 incompatible_weight_rule`.

(analysis-target-roi-discrete-realization)=
## 8. Realizacja dyskretna

### 8.1. Realizacja FDM CPU i FDM GPU

Po rozstrzygnięciu `target_scope` w kanonicznym porządku z-major maska
`active_mask_roi` (`Vec<u8>`, długość `nz_roi * ny_roi * nx_roi`) przekazywana
jest jednocześnie do `compute_transverse_basis`, `resample_tzyxc_grid`, ścieżek
Rust Rayon oraz przez FFI (`fullmag_pp_temporal_fft_req_v1.active_mask`,
`fullmag_pp_dispersion_req_v1.active_mask`) do natywnego silnika C++ OpenMP/MKL
i CUDA cuFFT. Przy downsamplingu blokowym komórka wyjściowa jest aktywna wtedy i
tylko wtedy, gdy co najmniej jedna źródłowa komórka bloku jest aktywna, a uśrednianie
obejmuje wyłącznie komórki aktywne. W `build_mode_outputs_from_packed` uśrednianie
grubościowe `mode_slice_2d` dzieli wyłącznie przez liczbę aktywnych komórek wzdłuż
osi $z$ dla danego $(i_x, i_y)$. W dyspersji `incoherent_orth` / `incoherent_z`
mianownik uwzględnia wyłącznie linie/warstwy zawierające aktywne komórki.

Dla jednowymiarowej dyspersji FDM na siatce o jednej kolumnie i wielu
wierszach domyślny kierunek to dodatnia oś $y$ (90°). Próbki w kolejnych
wierszach dzieli $d_y$. Dla tego kierunku Rust, CPU i CUDA wykonują
jednowymiarową FFT wzdłuż wierszy siatki z krokiem $d_y$. Oś wektora
falowego powstaje przez przesunięcie częstości przestrzennych FFT do
porządku rosnącego w rad/m. Interpolacja przekroju widma 2D zmieniłaby
położenie prążków na tej siatce. Gdy jedyną zmienną osią jest $x$,
domyślny kąt wynosi 0° i obowiązuje krok $d_x$. Wybór jawnego kąta
niezgodnego z jedyną dostępną osią zatrzymuje obliczenie w Analyze.
Siatka rozciągnięta tylko wzdłuż $z$ nie dostarcza próbek w płaszczyźnie.

W API v2 pole `TrajectoryPipelineSpec.mode_wavevector_rad_per_m` ma domyślnie
wartość pustą. W operacji `temporal_fft` dla jednej dodatniej częstotliwości
`focus_frequency_hz` można przekazać jedną wartość k wzdłuż osi mapy
(`axis_angle_deg`) lub parę kx, ky w rad/m. Rzut w Rust po czasowej FFT
CPU albo GPU jest krokiem rekonstrukcji na CPU. Odpowiedź pola powtarza
współrzędne wyboru. Parametr uczestniczy w kluczu cache i dotyczy
postprocessingu bez zmian w Python DSL i `ProblemIR`. Dla FEM węzłowego
opcja jest niedostępna na obu urządzeniach. Test z dwiema falami o tym
samym f i przeciwnych znakach k porównuje składowe rzeczywiste i urojone
w obu warstwach z rozwiązaniem analitycznym z tolerancją bezwzględną
$10^{-5}$ dla wejścia float32.

### 8.2. Realizacja FEM CPU (oraz granica FEM GPU)

Dla `fem_nodal` przed jakąkolwiek transformatą czasową wyznaczana jest tablica
wag węzłowych `weights[0..N_v]` z `FemMeshPayload` przez przycinanie 3D
półprzestrzeniami $\mathcal{B}$ i całkowanie funkcji kształtu $\phi_a$.
Węzły nieaktywne ($w_i = 0$) nie biorą udziału w obliczaniu `m0`, `e1/e2`,
`coherent_mean`, `incoherent_power`, `stft` ani w binarnym eksporcie `fem-mode`
(`FMVP v5` zawiera wyłącznie indeksy węzłów z $\mathcal{I}_{\mathrm{active}}$).
Klucz cache `compute_cache_key` haszuje znormalizowany `target_scope`,
`topology_fingerprint` oraz `mask_sha256`.

(analysis-target-roi-implementation-mapping)=
## 9. Mapowanie implementacji

Wszystkie równania z rozdziału 2 są przypisane do stabilnych symboli źródłowych
w rozdziale 13 (`source-code-index`) oraz pliku sąsiednim `.source-map.json`.

(analysis-target-roi-validation)=
## 10. Walidacja i bramki numeryczne

1. **Test dwuwarstwowy o rozłącznych częstotliwościach** (FDM jednosiatkowy oraz
   FDM Multilayer): warstwa 0 ($f_1 = 8\,\mathrm{GHz}, A_1 = 0.2, \mathbf{m}_0 = \hat{\mathbf{x}}$),
   warstwa 1 ($f_2 = 16\,\mathrm{GHz}, A_2 = 0.5, \mathbf{m}_0 = \hat{\mathbf{y}}$).
   Wybór pojedynczej warstwy musi tłumić obcą częstotliwość poniżej $10^{-12}$
   mocy piku, odtworzyć dokładną amplitudę, bazę poprzeczną i nieosłabiony
   `mode_slice_2d`.
2. **Przecięcie regionu z ROI, pusta maska, 4 kolejności osi i archiwum legacy**:
   identyczność wyników dla `t_x_y_z_c`, `t_z_y_x_c`, `soa_t_c_cell`, `flat_t_cell_c`;
   twardy błąd `empty_target_mask` przy pustym przecięciu; tryb `legacy_samples_only`
   bez akceptacji przypadkowych plików obok archiwum.
3. **Walidacja FEM (Carbon #3)**:
   - Zachowanie objętości przyciętej $\lvert\sum_i w_i - \operatorname{Vol}(\Omega_{\mathrm{dom}}\cap\mathcal{B})\rvert / \operatorname{Vol} < 10^{-12}$ dla `Tet4`, `Prism6`, `Pyramid5`, `Hex8`.
   - Ścisła addytywność przy podziale ROI $\mathcal{B} = \mathcal{B}_1 \cup \mathcal{B}_2$ oraz na współdzielonych węzłach granicznych regionów $\lvert w_i(A) + w_i(B) - w_i(A \cup B)\rvert < 10^{-12}\,W$.
   - Dokładność średniej pola liniowego na przyciętym `Tet4` ($< 10^{-12}$).
   - Odrzucenie indeksowego `roi_box`, braku siatki, niezgodnego `topology_fingerprint`,
     pustego ROI, błędnego `coordinate_frame` oraz wymuszonego niewspieranego GPU.
4. **Fala wzdłuż osi Y**. Dla 32 próbek przestrzennych i 64 czasowych
   maksimum fali biegnącej w dodatnim kierunku osi Y ma trafić w dodatni
   czwarty prążek przestrzenny i piąty czasowy. Krok wzdłuż X różni się
   od kroku wzdłuż Y. Sprawdzamy położenie maksimum w rad/m i Hz
   oraz porównujemy natywny wynik CUDA z CPU na tym samym wejściu.

(analysis-target-roi-limitations)=
## 11. Ograniczenia

- Ważona transformata czasowa FFT dla FEM z ciągłymi wagami $w_i$ jest obecnie
  wykonywana na CPU (wielowątkowy Rayon); natywne jądro CUDA dla ważonego
  `temporal_fft` FEM pozostaje poza zakresem etapu 1D (dyspersja FEM
  `fullmag_pp_fem_dispersion` posiada już ważoną ścieżkę CUDA cuBLAS).
- Dla zakrzywionych elementów $P_2$ przycinanie ROI odbywa się po ścianach
  wierzchołkowych $P_1$.
- Archiwa bez `target_domains.json` i bez powiązanego artefaktu członkostwa z tej
  samej potwierdzonej próby nie mogą odtwarzać tożsamości obiektów/regionów.

(analysis-target-roi-scientific-bibliography)=
## 12. Bibliografia naukowa

1. T. J. R. Hughes, *The Finite Element Method: Linear Static and Dynamic Finite Element Analysis*, Dover Publications (2000), ISBN 978-0-486-41181-1 (lumped mass & Lagrange shape-function integration).
2. M. G. Duffy, "Quadrature over a pyramid or cube of integrands with a singularity at a vertex", *SIAM J. Numer. Anal.* **19**(6), 1260–1262 (1982), doi:10.1137/0719090.
3. I. E. Sutherland, G. W. Hodgman, "Reentrant polygon clipping", *Communications of the ACM* **17**(1), 32–42 (1974), doi:10.1145/360767.360802.
4. R. D. McMichael, M. D. Stiles, "Magnetic normal modes of nanoelements", *J. Appl. Phys.* **97**, 10J901 (2005), doi:10.1063/1.1852191 (spatially resolved eigenmode and local power-spectrum extraction).
5. M. Dvornik, Y. Au, V. V. Kruglyak, "Micromagnetic simulations in magnonics", *Topics in Applied Physics* **125**, 101–115 (2013), doi:10.1007/978-3-642-30247-3_8.

(analysis-target-roi-source-code-index)=
## 13. Indeks kodu źródłowego

| ID źródła | Ścieżka | Symbol / Kotwica | Odpowiedzialność | Status dowodu |
|---|---|---|---|---|
| `zarr-target-writer` | `crates/fullmag-runner/src/autosave_zarr.rs` | `ZarrAutosaveWriter` | Zapis metadanych etapu Zarr, `fem_mesh.json`, `target_domains.json` oraz tablic `domains/` | `source_only_unqualified` |
| `zarr-target-payload` | `crates/fullmag-runner/src/autosave_zarr.rs` | `ZarrTargetDomainsPayload` | Budowa katalogu domen `fullmag.zarr_target_domains.v1` dla FDM, FDM Multilayer i FEM z `ProblemIR` i `ExecutionPlanIR` | `source_only_unqualified` |
| `schema-pipeline-spec` | `crates/fullmag-api/src/schemas/trajectory_postprocessing.rs` | `TrajectoryPipelineSpec` | Kontrakt żądania potoku postprocessingu wraz z `target_scope` i `compute_device` | `source_only_unqualified` |
| `schema-inspect-resp` | `crates/fullmag-api/src/schemas/trajectory_postprocessing.rs` | `TrajectoryInspectResponse` | Kontrakt inspekcji metadanych wraz z `target_catalog` i `simulation_provenance` | `source_only_unqualified` |
| `fdm-target-resolve` | `crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_target_scope.rs` | `resolve_fdm_execution_target` | Rozstrzyganie `target_scope`, masek `[nz,ny,nx]`, natywnych warstw Multilayer oraz fizycznego ROI FDM | `source_only_unqualified` |
| `fem-target-resolve` | `crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_target_scope.rs` | `resolve_fem_execution_target` | Walidacja fail-closed `fem_nodal` (odrzucenie `roi_box`, sprawdzenie siatki i odcisku topologii) i budowa wag przed obliczeniami | `source_only_unqualified` |
| `fem-roi-clip` | `crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_target_scope.rs` | `clip_tet_to_box` | Dokładne przycinanie 3D czworościanów półprzestrzeniami fizycznego prostopadłościanu ROI | `source_only_unqualified` |
| `fem-target-weights` | `crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_target_scope.rs` | `compute_fem_target_weights` | Obliczanie skupionych wag objętościowych dla przycinanych `Tet4`, `Prism6`, `Pyramid5`, `Hex8` z zachowaniem objętości na współdzielonych węzłach | `source_only_unqualified` |
| `masked-transverse-basis` | `crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_postprocessing.rs` | `compute_transverse_basis` | Wyznaczanie lokalnej bazy poprzecznej $(\hat{\mathbf{m}}_0, \hat{\mathbf{e}}_1, \hat{\mathbf{e}}_2)$ wyłącznie po aktywnych komórkach/ważonych węzłach Target | `source_only_unqualified` |
| `fem-weighted-fft` | `crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_postprocessing.rs` | `run_fem_weighted_temporal_fft` | Ważona transformata FFT FEM (Method 1 i 2 + ekstrakcja modów aktywnych węzłów) z filtrowaniem DOF przed obliczeniami | `source_only_unqualified` |
| `native-fft-bridge` | `crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_postprocessing_native.rs` | `try_native_temporal_fft` | Most FFI przekazujący `active_mask` do natywnego FFT CPU/CUDA | `source_only_unqualified` |
| `native-disp-bridge` | `crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_postprocessing_native.rs` | `try_native_dispersion` | Most FFI przekazujący `active_mask` do natywnej dyspersji CPU/CUDA | `source_only_unqualified` |
| `native-cpp-fft` | `backends/postprocess/cpu/postprocess_cpu.cpp` | `fullmag_pp_temporal_fft` | Natywna realizacja CPU/CUDA czasowego FFT z obsługą `active_mask` | `source_only_unqualified` |
| `native-cpp-disp` | `backends/postprocess/cpu/postprocess_cpu.cpp` | `fullmag_pp_dispersion` | Natywna realizacja CPU/CUDA dyspersji 1D/2D z obsługą `active_mask` | `source_only_unqualified` |
| `rust-fdm-disp` | `crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_postprocessing.rs` | `run_dispersion_1d` | Dobór osi przestrzennej i prążków dyspersji FDM na siatce regularnej | `source_only_unqualified` |
| `cuda-fdm-disp` | `backends/postprocess/gpu/cuda/postprocess_cuda.cu` | `cuda_run_dispersion` | Jednowymiarowa transformata wzdłuż wybranej osi na CUDA | `source_only_unqualified` |
| `fdm-disp-axis-test` | `backends/postprocess/tests/postprocess_contract_test.cpp` | `void test_dispersion_y_only_grid` | Próba fali biegnącej na siatce o jednej kolumnie | `source_only_unqualified` |
| `fdm-single-k` | `crates/fullmag-api/src/router_v2/handlers/analysis/trajectory_mode_projection.rs` | `project_spatial_mode` | Rzut składowych zespolonych na wskazany wektor falowy po masce i przed redukcją do 2D | `source_only_unqualified` |
| `mode-xyz` | `apps/control-room/src/shared/domain/analysis/fftModeChannels.ts` | `modeChannelAxes` | Przeliczenie zespolonych składowych z bazy poprzecznej na osie XYZ | `source_only_unqualified` |
| `native-cpp-fem-disp` | `backends/postprocess/cpu/postprocess_cpu.cpp` | `fullmag_pp_fem_dispersion` | Ważona dyspersja nieustrukturyzowana FEM (OpenMP GEMM + CUDA cuBLAS ZGEMM) | `source_only_unqualified` |
| `fem-mag-node-set` | `crates/fullmag-api/src/router_v2/handlers/data/fields.rs` | `magnetic_node_index_set` | Wyznaczanie magnetycznych węzłów kanonicznych FEM | `source_only_unqualified` |
| `fem-lumped-ref` | `crates/fullmag-runner/src/hysteresis.rs` | `fem_accumulate_cell_nodal_moment_weights` | Referencyjne skupione wagi objętościowe dla nieprzycinanych `Tet4`/`Prism6`/`Pyramid5`/`Hex8` | `source_only_unqualified` |
