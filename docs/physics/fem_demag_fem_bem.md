# FEM Fredkin–Koehler: demagnetyzacja otwartej granicy

- Status: implementacja operatora hierarchicznego FEM/BEM CPU oraz ścisłego
  operatora device-resident GPU; managed runtime i walidacja fizyczna filmu
  500 x 500 x 10 nm pozostają NOT VERIFIED do czasu świeżego receiptu
- Wersja dokumentu: 2026-09-02
- Zakres: body-only tet4, skalarne FEM P1, hierarchiczny BEM CPU i CUDA/Hypre
  BEM GPU
- Powiązane dokumenty: docs/physics/fem_demag_poisson.md,
  docs/physics/0106-fem-mixed-prism-pyramid-shared-domain.md,
  docs/physics/0870-fem-bem-demag-open-boundary.md,
  docs/specs/capability-matrix-v0.md
- Source map: docs/physics/fem_demag_fem_bem.source-map.json

(problem-statement)=
## 1. Problem fizyczny

Jednorodny lub niejednorodny magnetyk zajmuje domenę $\Omega_m$ bez sztucznego
airboxa. Szukane pole demagnetyzujące ma spełniać warunek otwartej przestrzeni
oraz zanikać w nieskończoności. Realizacja Fredkina–Koehlera rozdziela problem
na objętościowy problem Neumanna FEM i korektę harmoniczną wyznaczaną przez
operator całkowy na rzeczywistej granicy $\Gamma=\partial\Omega_m$.

W Fullmag jest to osobna rodzina od Poisson–Robin na domenie magnetyk + airbox.
Nie wolno utożsamiać zgodności solvera z jedną granicą, jednym rzędem lub
jednym artefaktem z konwergencją rozwiązania w otwartej przestrzeni.

Aktualny kontrakt wykonawczy jest celowo wąski: aktywny magnetyk musi mieć
typowane elementy tet4, skalarna przestrzeń potencjału jest P1, a produkcyjna
realizacja CPU używa operatora hierarchicznego H2. Mały
DenseDemagBemOperator pozostaje wyłącznie oracle’em referencyjnym. GPU ma
osobną, spłaszczoną realizację CUDA z device Hypre dla obu potencjałów i nie
może przejść na CPU. prism6, pyramid5 i P2 są poza kontraktem FK.

(governing-equations)=
## 2. Równania i konwencja znaków

### 2.1. Magnetostatyka

Niech $\mathbf m$ będzie zredukowaną magnetyzacją, a
$\mathbf M=M_s\mathbf m$ magnetyzacją w jednostkach SI. W domenie bez prądu
swobodnego:

```{math}
:label: eq-fem-bem-magnetostatics
\nabla\cdot(\mathbf H_\mathrm{demag}+\mathbf M)=0,
\qquad
\mathbf H_\mathrm{demag}=-\nabla u,
\qquad
\Delta u=\nabla\cdot\mathbf M.
```

Potencjał skalarny $u$ ma jednostkę $\mathrm A$, a jego gradient jest polem w
$\mathrm{A\,m^{-1}}$. Energia demagnetyzacji używana przez FEM/BEM jest:

```{math}
:label: eq-fem-bem-energy
E_\mathrm d=-\frac{\mu_0}{2}
\int_{\Omega_m}M_s\,\mathbf m\cdot\mathbf H_\mathrm{demag}\,\mathrm dV.
```

Współczynnik $1/2$ zapobiega podwójnemu zliczeniu energii pola własnego.

### 2.2. Rozdział Fredkina–Koehlera

Pierwszy potencjał $u_1$ rozwiązuje objętościowy problem Neumanna z tym samym
źródłem $\nabla\cdot\mathbf M$ i naturalnym strumieniem magnetycznym na
$\Gamma$. Jest określony z dokładnością do stałej; dla każdej spójnej
składowej magnetyka wprowadzany jest osobny warunek gauge.

Drugi potencjał $u_2$ jest harmoniczny w $\Omega_m$:

```{math}
:label: eq-fem-bem-harmonic-correction
\Delta u_2=0\quad\text{w } \Omega_m,
\qquad
u=u_1+u_2,
\qquad
\mathbf H_\mathrm{demag}=-\nabla(u_1+u_2).
```

Jego wartości brzegowe wynikają z reprezentacji całkowej Green’a z
$G(\mathbf x,\mathbf y)=1/(4\pi\lVert\mathbf x-\mathbf y\rVert)$ oraz z
wartości $u_1$ na $\Gamma$. W dyskretyzacji Fullmag near-blocki przechowują
dokładny kernel Lindholma, a admissible far-blocki deterministyczne czynniki
ACA $UV^T$. Globalna macierz $N_b\times N_b$ nie jest tworzona w ścieżce
produkcyjnej; DenseDemagBemOperator jest tylko małym oracle’em.

### 2.3. Kontrast z Poisson–Robin

Poisson–Robin rozwiązuje pojedynczy potencjał na domenie z airboxem i stosuje
warunek truncacji na sztucznej granicy $\Gamma_R$:

```{math}
:label: eq-poisson-robin-truncation
\Delta u=\nabla\cdot\mathbf M\quad\text{w } \Omega_m\cup\Omega_a,
\qquad
a_Ru+b_R\,\partial_nu=0\quad\text{na } \Gamma_R.
```

Parametry $a_R,b_R$ należą do kontraktu airbox i nie są parametrami FK.
Mieszana topologia prism6+pyramid5+tet4 pozostaje w bieżącym solverze
Poisson jawnym kontraktem P1. Specjalny fem_demag_accuracy_contract wymaga
all-tet i potencjału P2; planner odrzuca piramidy przed uruchomieniem zamiast
udawać P2 przez ciche obniżenie rzędu.

(symbols-and-si-units)=
## 3. Symbole i jednostki SI

| Symbol / nazwa | Znaczenie | Jednostka SI |
|---|---|---:|
| $\Omega_m$ | domena magnetyczna | $\mathrm{m^3}$ |
| $\Gamma$ | zewnętrzna granica magnetyka | $\mathrm{m^2}$ |
| $\mathbf m$ | zredukowana magnetyzacja | $1$ |
| $M_s$ | magnetyzacja nasycenia | $\mathrm{A\,m^{-1}}$ |
| $\mathbf M$ | magnetyzacja, $M_s\mathbf m$ | $\mathrm{A\,m^{-1}}$ |
| $u,u_1,u_2$ | potencjał skalarny | $\mathrm A$ |
| $\mathbf H_\mathrm{demag}$ | pole demagnetyzujące | $\mathrm{A\,m^{-1}}$ |
| $\mu_0$ | przenikalność próżni | $\mathrm{H\,m^{-1}}$ |
| $G$ | funkcja Green’a 3D | $\mathrm{m^{-1}}$ |
| $N_b$ | liczba węzłów granicy BEM | $1$ |
| $E_\mathrm d$ | energia demagnetyzacji | $\mathrm J$ |
| $a_R,b_R$ | współczynniki warunku Robin | zależne od normalizacji |
| $K_{\mathrm{neumann}}, K_{\mathrm{dirichlet}}$ | dyskretne macierze sztywności SPD dla $u_1$ i $u_2$ po eliminacji gauge / brzegu | $\mathrm{m}$ |
| $C$ | liczba spójnych składowych aktywnej domeny magnetycznej $\Omega_m$ | $1$ |
| $\hat{M}_{\mathrm{peak},1}, \hat{M}_{\mathrm{peak},2}$ | szczytowe oszacowanie VRAM analizy `cuDSS` dla układów $u_1$ i $u_2$ | $\mathrm{B}$ |
| $\hat{M}_{\mathrm{stable},1}$ | stały koszt VRAM czynnika `cuDSS` układu $u_1$ po faktoryzacji | $\mathrm{B}$ |
| $B$ | efektywny budżet VRAM dostępny dla pary czynników `cuDSS` | $\mathrm{B}$ |
| $w, g$ | niewiadoma układu $u_2$ po odjęciu liftu oraz lift wartości brzegowych | $\mathrm A$ |
| $C, r, b$ | (tylko 8.4) preconditioner, rezyduum i prawa strona układu liniowego | zależne od układu |
| $\varepsilon_{\mathrm{rtol}}, \varepsilon_{\mathrm{solver}}$ | żądana tolerancja certyfikacji rezyduum oraz wewnętrzny próg solvera Krylowa ($0.1\,\varepsilon_{\mathrm{rtol}}$) | $1$ |

W kodzie długości są przechowywane w metrach. Nie wolno zastępować
względnych tolerancji geometrycznych stałymi absolutnymi dobranymi dla jednej
skali nanometrowej.

(assumptions-and-validity)=
## 4. Założenia i granice ważności

- brak prądu swobodnego i skalarna reprezentacja pola w domenie objętości;
- body-only: brak elementów airbox w tym operatorze;
- aktywna topologia: tet4, bez zduplikowanych węzłów elementu i z dodatnią
  objętością;
- potencjał: P1, bez niejawnego mapowania wielomianowego rzędu wyższego;
- granica: dokładny zbiór faset count == 1 aktywnych tetraedrów, zamknięty
  krawędziowo i wierzchołkowo;
- materiał i magnetyzacja spoza $\Omega_m$ nie są dodawane do RHS ani energii;
- dense BEM służy do małych przypadków referencyjnych; limit alokacji jest
  sprawdzany przed utworzeniem macierzy;
- hierarchiczny CPU BEM raportuje deterministyczny fingerprint, near/far
  blocks, observed rank, resident bytes i estymatę błędu z niezależnych probes;
  estymata nie jest dowodem analitycznego error bound;
- GPU uploaduje spłaszczone near/far blocks raz w setupie. Apply, oba solve’y,
  recovery i redukcja energii pozostają w ścieżce device; receipt z niezerowym
  host-operator mask lub transferem hot-loop kończy kwalifikację;
- model nie jest dowodem jakości meshera ani dowodem zbieżności dla filmu
  500 x 500 x 10 nm.

(python-api)=
## 5. Python DSL

Publiczny wybór realizacji zachowuje istniejący kontrakt:

```python
# %%
import fullmag as fm

fm.Demag(model="fredkin_koehler")
# równoważnie:
fm.Demag(realization="fredkin_koehler")
```

| Python | Typ | Domyślnie | Jednostka SI | Walidacja | Znaczenie | Wsparcie backendu | ProblemIR |
|---|---|---|---|---|---|---|---|
| Demag.model | str or None | None | 1 | airbox, bem, fredkin_koehler lub fmm | żądany model demagnetyzacji | FEM CPU | energy_terms[kind=demag].realization |
| Demag.variant | str or None | None | 1 | auto, dirichlet lub robin wyłącznie dla airbox | wariant modelu airbox | FEM CPU | energy_terms[kind=demag].realization |
| Demag.realization | str or None | None | 1 | istniejąca nazwa realization; nie łączyć z model | zgodność wsteczna wyboru realizacji | FEM CPU | energy_terms[kind=demag].realization |

Kanoniczny fragment IR jest:

```json
{"kind": "demag", "realization": "fredkin_koehler"}
```

Python nie przyjmuje osobnego przełącznika na dense/H2/FMM. To jest szczegół
resolved realization, capability i provenance, a nie nowa semantyka fizyczna.

(problem-ir)=
## 6. ProblemIR, planner i provenance

RequestedFemDemagIR::FredkinKoehler wymaga body-only mesh i nie wymaga
airboxa. Planner rozwiązuje go do
ResolvedFemDemagIR::FredkinKoehler. CPU i GPU są osobnymi realizacjami tego
samego modelu: CPU używa hierarchii H2, a GPU używa spłaszczonych bloków
near/far oraz Hypre na device. Plan powinien zachować requested model,
resolved model, device, precision, topology, FE order, boundary-node count i
operator mode; sama obecność resolved planu nie jest dowodem runtime ani
walidacji fizycznej.

Metadata fem_demag_accuracy_contract ma schemat
fullmag.fem.demag_accuracy.v1. Wymaga Poisson airbox,
required_potential_order=2, required_topology=all_tet i odrzuca każdą
piramidę oraz PBC. Jest to osobny profil dokładności, nie automatyczna zmiana
ścieżki zwykłego mieszanego P1.

Deklaracja `fem_demag_accuracy_contract` musi przetrwać eksport Python → builder
→ Scene → kanoniczny skrypt → ProblemIR. Scene przechowuje ją jako osobne,
opcjonalne i walidowane pole study; renderer odtwarza dokładną wartość przez
`study.runtime_metadata(...)`. Brak deklaracji nie nadaje profilowi statusu
zweryfikowanego. Walidacja rozwiązanego demag, topologii i rzędu pozostaje
obowiązkiem plannera; samo zachowanie metadanych nie dowodzi wykonania solvera.

(round-trip-and-failure-semantics)=
## 7. Round-trip i semantyka błędów

Eksport i ponowne wczytanie zachowują nazwę fredkin_koehler; brak airboxa nie
może zostać zamieniony na airbox bez jawnej decyzji planner’a. Walidacja
kończy się przed złożeniem macierzy, jeżeli:

Kontrakt rozróżnia `requested intent` od `resolved execution`; `validation errors`
opisują odrzucone dane, a `unsupported combinations` kończą się
fail-closed zamiast niejawnego fallbacku.

- CSR elementów lub faset jest niekompletny, niezgodny typowo albo ma indeks
  poza zakresem;
- aktywny element nie jest TET4, ma powtórzony węzeł, niefinitywne punkty lub
  zerową/zdegenerowaną objętość;
- jawne fasety są niepełne, zdublowane, wewnętrzne, dodatkowe albo nie tworzą
  dokładnie zewnętrznego zbioru;
- powierzchnia ma krawędź o liczności innej niż dwa, niespójne orientacje lub
  rozspojony link wierzchołka;
- dense reference przekracza dense_reference_max_boundary_nodes albo
  przepełnia rozmiar/budżet bajtów;
- hierarchiczny operator przekracza budżet bloków/pamięci albo probe błędu
  przekracza tolerancję;
- liczba gauge nie pasuje do spójnych składowych Neumanna.

Każdy taki przypadek zwraca opisany błąd. Nie wolno zastępować błędu pustą
macierzą, zerowym kątem bryłowym, zerowymi wagami ani cichym CPU fallbackiem
dla żądania GPU.

(discrete-realization)=
## 8. Dyskretna realizacja

### 8.1. Ekstrakcja granicy

build_demag_boundary_surface buduje rekordy czterech ścian każdego aktywnego
TET4. Klucz ściany jest posortowaną trójką węzłów; ściany występujące raz są
zewnętrzne, a występujące dwa razy są wewnętrzne. Trzeci właściciel jest
nie-manifold i kończy się błędem.

Jeżeli wejście zawiera jawne fasety, ich zbiór kluczy musi być identyczny ze
zbiorem ścian zewnętrznych. Kolejność węzłów może być permutowana lub
odwrócona, ponieważ normalna jest ponownie orientowana względem węzła
przeciwległego tetraedru. Wynik publikuje:

- boundary_nodes — globalne węzły granicy;
- global_to_boundary — mapowanie węzeł → gęsty wiersz lub -1;
- triangles — zewnętrzne trójkąty z normalną na zewnątrz;
- unit_normals — skończone normalne jednostkowe;
- triangle_areas — dodatnie pola;
- charakterystyczną długość używaną przez testy względnej geometrii.

Po ekstrakcji sprawdzane są krawędzie bez orientacji, przeciwne kierunki
każdej pary oraz ciągłość linku każdego wierzchołka. Sam fakt znalezienia
faset count == 1 nie jest dowodem watertight surface.

### 8.2. Gauge Neumanna

Graf aktywnych tetraedrów łączy elementy przez wspólny węzeł. Dla każdej
spójnej składowej wybierany jest deterministycznie najmniejszy globalny węzeł.
Workspace mapuje go na prawidłowy true DOF P1, a operator Neumanna eliminuje
wszystkie te DOF-y. RHS kopiuje wspólny demag RHS i zeruje dokładnie tę listę.

### 8.3. Operator hierarchiczny CPU

`HierarchicalDemagBemOperator` buduje medianowe drzewa klastrów węzłów
docelowych i trójkątów źródłowych. Pary nieadmissible zapisują dokładne wpisy
Lindholma w blokach near. Pary admissible są kompresowane deterministycznym
ACA do czynników $UV^T$ z limitem rzędu i kontrolą pivotu. Diagonalny wkład
kątów bryłowych pozostaje jawny; globalna macierz $N_b^2$ nie jest
materializowana. Workspace operatora zawiera scratch dla `apply`, więc
powtórne zastosowanie nie alokuje buforów zależnych od liczby węzłów.

DenseDemagBemOperator składa macierz wierszami. Diagonalny wkład używa sumy
kątów bryłowych przy węźle granicy, a pozadiagonalne wkłady liniowych funkcji
kształtu trójkąta w formulacji Lindholma. Wszelkie przypadki pokrywającego się
wierzchołka, zerowej krawędzi, niedozwolonego logarytmu lub niefinitycznego
wyniku są błędem kontrolowanym.

Dense reference ma złożoność i pamięć $O(N_b^2)$ i jest chroniony guardem
przed `matrix_.assign`; nie jest fallbackiem operatora hierarchicznego.
Kontrola jakości hierarchii wykonuje ograniczoną, deterministyczną serię
niezależnych probes/residual estimates. `relative_error_estimate` jest
estymatą diagnostyczną, nie analityczną gwarancją błędu; przekroczenie
tolerancji kończy budowę błędem. Budżety pamięci, liczby bloków i wpisów są
sprawdzane przed alokacją.

### 8.4. Solve CPU: norma stopu i skala rezyduum

Oba układy CPU rozwiązuje HYPRE PCG z preconditionerem $C$ (BoomerAMG).
Domyślnie HYPRE PCG kończy iteracje w normie ważonej preconditionerem, a wynik
jest certyfikowany w normie euklidesowej:

```{math}
:label: eq-fem-bem-cpu-stopping-norm
\frac{\langle C r, r\rangle}{\langle C b, b\rangle}\le\varepsilon_{\mathrm{solver}}^2
\quad\not\Rightarrow\quad
\frac{\lVert r\rVert_2}{\lVert b\rVert_2}\le\varepsilon_{\mathrm{rtol}},
\qquad r=b-Ax.
```

Stosunek obu miar zależy od widma $C$ i $b$, a nie od żądanej tolerancji.
Dlatego samo zaostrzenie $\varepsilon_{\mathrm{rtol}}$ nie usuwa odrzucenia:
próg solvera i próg certyfikacji maleją razem. Solver CPU ustawia więc
`HYPRE_PCGSetTwoNorm(1)` i stosuje $\varepsilon_{\mathrm{solver}}$ z
równania {eq}`eq-fem-bem-residual-cert`, tak jak CPU Poisson i GPU FK. Po
każdym solve liczone jest niezależnie $\lVert b-Ax\rVert_2$. Jeżeli solver
zgłosił zbieżność, a prawdziwe rezyduum przekracza
$\varepsilon_{\mathrm{rtol}}$, następują najwyżej dwa restarty z bieżącego
przybliżenia, w ramach tego samego budżetu iteracji. Kryterium akceptacji się
nie zmienia.

Układ $u_2$ jest rozwiązywany w postaci z liftem $g$, gdzie $g=u_2$ na
$\Gamma$ i $g=0$ w węzłach wewnętrznych:

```{math}
:label: eq-fem-bem-cpu-lift
K_{\mathrm{dirichlet}}\,w=b_w,
\qquad
b_w=\begin{cases}-(Kg)_i & i\notin\Gamma\\ 0 & i\in\Gamma\end{cases},
\qquad
u_2=w+g.
```

Po `EliminateRowCol` (`DIAG_ONE`) wiersze brzegowe mają na diagonali $1$, a
wpisy wewnętrzne sztywności skalują się jak długość elementu w metrach
(około $10^{-8}$). Wpisanie wartości brzegowych do prawej strony zdominowałoby
$\lVert b\rVert_2$ potencjałem na $\Gamma$, więc $u_2$ bez rozwiązanego
wnętrza mogłoby przejść certyfikację w normie euklidesowej. W postaci z liftem
rezyduum odnosi się wyłącznie do obciążenia wnętrza. Oba zapisy mają to samo
rozwiązanie dokładne.

#### Odświeżenie pola w niezmienionym stanie (CPU)

Końcowe odświeżenie pól w przyjętym stanie startuje z zapisanych $u_1$ i $u_2$,
które są już rozwiązaniem dla tego samego $\mathbf m$. Solver i tak wykonywał co
najmniej jedną iterację. HYPRE PCG nie sprawdza rezyduum przybliżenia
początkowego, a szeregowy CG z MFEM (`FULLMAG_FEM_FEM_BEM_LINEAR_SOLVER=serial`)
odnosi próg do rezyduum początkowego, więc zbieżny start też nie kończy pracy.
Odświeżone pole różniło się od przyjętego i runner odrzucał przebieg.

Migawka stanu (`context_snapshot_stats_mfem`) może dlatego zezwolić solverowi na
zachowanie zapisanego rozwiązania $x_0$ według reguły
{eq}`eq-fem-bem-refresh-accept`, tej samej co na GPU:

- $\lVert Kx_0-b\rVert_2$ jest liczone niezależnie, dla prawej strony złożonej od
  nowa z bieżącego $\mathbf m$. Dla $u_2$ prawa strona $b_w$ wynika z nowego
  zastosowania operatora BEM, a $x_0$ ma wyzerowane wiersze brzegowe (postać z
  liftem).
- Spełniony warunek daje zero iteracji, a wynikiem jest zapisane rozwiązanie bez
  zmiany bitów. W przeciwnym razie solve przebiega jak dotąd.
- Zgody nie ma przy starcie od zera (`fresh_initial_guess_required`).
- Etapy RK i minimalizatory nie dają zgody, więc nie płacą za dodatkowe mnożenie.
  Minimalizatory CPU wołają tę samą funkcję migawki dla stanów próbnych, dlatego
  zgoda jest jej jawnym argumentem. Przekazują ją tylko migawka publicznego ABI
  (`fullmag_fem_backend_snapshot_stats`) oraz migawki po wycofaniu kroku.

Granica porównania w runnerze i progi rezyduum się nie zmieniają.

### 8.5. Operator device-resident GPU

`GpuDemagFemBemWorkspace` spłaszcza te same deterministyczne bloki near/far
oraz fingerprint CPU do buforów CUDA. Setup wykonuje jeden upload operatora;
kernel liczy near sumy i $U(V^Tx)$ dla far blocks. Oba skalarne układy $u_1$
(Neumann z eliminacją gauge) oraz $u_2$ (Dirichlet na $\Gamma$) żyją wyłącznie
na węzłach P1 ciała magnetycznego $\Omega_m$ (`TET4`, bez airboxa).

#### Dowód ścisłej dodatniej określoności (SPD) dla $u_1$ i $u_2$

Bazowa macierz sztywności $K_{ij}=\int_{\Omega_m}\nabla\varphi_i\cdot\nabla\varphi_j\,\mathrm dV$
jest symetryczna dodatnio półokreślona ($K=K^T\succeq 0$), a wymiar jej jądra
jest równy liczbie spójnych składowych $C$ ciała magnetycznego:

- Dla $u_1$ funkcja `collect_neumann_gauge_nodes` wyznacza minimalny globalny
  węzeł $\mathrm{tdof}_c$ w każdej spójnej składowej $c\in\{1,\dots,C\}$, a
  symetryczne `EliminateRowCol` (`DIAG_ONE`) wymusza $v_{\mathrm{tdof}_c}=0$.
  Warunek $v^T K_{\mathrm{neumann}} v = 0$ implikuje $\nabla v_h = 0$ oraz
  $v_{\mathrm{tdof}_c}=0$ na każdej spójnej składowej, skąd $v\equiv 0$, czyli
  $K_{\mathrm{neumann}}\succ 0$ (ściśle SPD).
- Dla $u_2$ eliminacja `EliminateRowCol` obejmuje wszystkie unikalne węzły
  brzegowe $\Gamma=\partial\Omega_m$, dając blokową strukturę
  $K_{\mathrm{dirichlet}}=\mathrm{diag}(K_{\mathrm{int,int}},I_\Gamma)\succ 0$
  (ściśle SPD), z prawą stroną $b_w$ zerową na $\Gamma$ (postać z liftem
  poniżej).

```{math}
:label: eq-fem-bem-spd-operators
K_{\mathrm{neumann}} = K_{\mathrm{neumann}}^T \succ 0,
\qquad
K_{\mathrm{dirichlet}} = K_{\mathrm{dirichlet}}^T \succ 0,
\qquad
\dim\ker K = C.
```

Ścisła dodatnia określoność gwarantuje matematyczną poprawność faktoryzacji
Cholesky’ego `CUDSS_MTYPE_SPD` dla obu układów.

#### Lift wartości brzegowych $u_2$ na urządzeniu

Tor GPU rozwiązuje ten sam układ z liftem co CPU
({eq}`eq-fem-bem-cpu-lift`), z tego samego powodu: potencjał na $\Gamma$ w
prawej stronie zdominowałby $\lVert b_2\rVert_2$ i norma euklidesowa nie
mierzyłaby rezyduum wnętrza. Podział pracy w hot loop:

1. `fullmag_cuda_fem_bem_build_dirichlet_rhs` zapisuje $-(Kg)_i$ w wierszach
   wewnętrznych i $0$ w wierszach brzegowych.
2. Bufor `poisson_solution` przechowuje niewiadomą $w$, a nie $u_2$. Przed
   każdym solve wiersze brzegowe przybliżenia początkowego są zerowane na
   urządzeniu. Historia predyktora ciepłego startu również zawiera $w$;
   ekstrapolacja liniowa zachowuje zero na $\Gamma$. Wycofanie kroku i
   unieważnienie predyktora nie zmieniają tej reprezentacji, a odrzucony solve
   zeruje bufor.
3. `fullmag_cuda_fem_bem_combine_potentials` składa $u=u_1+w+g$ na urządzeniu,
   biorąc $g$ z bufora wyniku BEM. Żaden krok nie dodaje transferu host–device
   ani bariery.

Certyfikacja {eq}`eq-fem-bem-residual-cert` dla $u_2$ używa więc
$\lVert K_{\mathrm{dirichlet}}w-b_w\rVert_2/\lVert b_w\rVert_2$, czyli
rezyduum względem obciążenia wnętrza. Próg się nie zmienia. To samo kryterium
obowiązuje dla HYPRE Krylov i `cuDSS`.

Jeżeli siatka nie ma węzłów wewnętrznych (na przykład film o grubości jednego
elementu), to $b_w\equiv 0$ i $w=0$ jest rozwiązaniem dokładnym. Solve $u_2$
jest wtedy pomijany z zerową liczbą iteracji, ponieważ HYPRE PCG kończy pracę
dla zerowej prawej strony bez ustawienia flagi zbieżności.

#### Odświeżenie pola w niezmienionym stanie (HYPRE Krylov)

Runner odświeża pola w przyjętym stanie końcowym i porównuje je węzeł po węźle z
polami przyjętymi. Magnetyzacja jest wtedy ta sama, więc bufory $u_1$ i $w$ są
już rozwiązaniem. HYPRE PCG nie sprawdza jednak rezyduum przybliżenia
początkowego: test stopu następuje dopiero po pierwszej iteracji. Każde
odświeżenie przesuwało więc poprawne rozwiązanie o jedną iterację, a otrzymana
różnica pola mogła przekroczyć granicę porównania.

Odświeżenie migawki (`gpu_rk_snapshot_current_state`) przekazuje dlatego do
solvera zgodę na przyjęcie przybliżenia początkowego $x_0$. Solver liczy na
urządzeniu niezależne rezyduum dla prawej strony złożonej od nowa z bieżącego
$\mathbf m$ i pomija iteracje, jeżeli

```{math}
:label: eq-fem-bem-refresh-accept
\lVert b\rVert_2 > 0
\quad\text{i}\quad
\lVert K x_0 - b\rVert_2 \le
\max\!\bigl(\varepsilon_{\mathrm{solver}}\lVert b\rVert_2,\; \varepsilon_{\mathrm{atol}}\bigr),
\qquad
\varepsilon_{\mathrm{solver}} = 0.1\,\varepsilon_{\mathrm{rtol}}.
```

Jest to kryterium stopu samego PCG, ostrzejsze niż certyfikacja
{eq}`eq-fem-bem-residual-cert`. Progi rezyduum i granica porównania w runnerze
się nie zmieniają. Tor CPU stosuje to samo kryterium (sekcja 8.4). Na GPU
obowiązują też następujące reguły:

- Jeżeli warunek nie jest spełniony, na przykład po zmianie $\mathbf m$, solve
  przebiega jak dotąd i jest certyfikowany po zakończeniu.
- Pominięty solve zgłasza zero iteracji i niezależnie policzone rezyduum. Prawa
  strona, operator BEM i odzyskanie pola są wykonywane zawsze.
- Etapy RK i minimalizatory nie przekazują tej zgody, więc hot loop nie dostaje
  dodatkowego mnożenia ani odczytu skalarów z tego powodu. Przyjęte odświeżenie wykonuje jedno
  mnożenie macierzy i jeden odczyt pary norm na układ, czyli tyle samo barier
  certyfikacji co wcześniej, bez iteracji PCG.
- Zgoda jest ignorowana dla `cuDSS`, dla startu od zera i wewnątrz aktywnej
  próby recepty wykonania, ponieważ recepta wymaga wykonanego preconditionera.

#### Cel solve w etapach RK i predyktor ciepłego startu (HYPRE Krylov)

Dyspozytor RK (`rk_demag_dispatch.cu`) przekazuje do toru FK cel solve, czas
etapu $t_{\mathrm{eval}}$ i krok $\Delta t$. Cel „etap RK” dostają tylko
wywołania z czasem etapu, czyli etapy Heuna, RK4, RK23 i RK45, końcowe
odświeżenie przyjętego kroku oraz migawka stanu. Minimalizatory bezpośrednie
(PGBB i NCG) oraz ewaluacja pola dla transportu tunelowego korzystają z tego
samego dyspozytora bez czasu etapu. Nie są etapami RK, więc zachowują cel
„odświeżenie obserwabli”.

| Wywołanie | Predyktor | Niezależne rezyduum po solve |
|---|---|---|
| etap RK i końcowe odświeżenie kroku | tak | nie, z wyjątkami podanymi niżej |
| migawka stanu | historia zachowana, bez ekstrapolacji | tak |
| PGBB, NCG, transport tunelowy | nie, historia unieważniona | tak |
| start od zera wymuszony przez minimalizator | nie, historia unieważniona | tak |

**Predyktor.** Przybliżeniem początkowym PCG jest ekstrapolacja liniowa
{eq}`eq-demag-linear-predictor` z dwóch ostatnich przyjętych kroków, osobno dla
$u_1$ i dla $w$. Obowiązują te same warunki co w torze Poissona
({eq}`eq-demag-predictor-guards`). Jeżeli któryś nie jest spełniony, solve
startuje z ostatniego rozwiązania. Predyktor zmienia wyłącznie punkt startu, a
kryterium stopu pozostaje bez zmian. Dla `cuDSS` cel solve nie ma wpływu na
obliczenia.

**Historia.** Para $(u_1,w)$ jest zapisywana dopiero po przyjęciu kroku.
Odrzucona próba unieważnia historię i wymusza start od zera w pierwszym solve
powtórzonej próby, więc rozwiązanie z odrzuconego stanu nie wchodzi ani do
ekstrapolacji, ani do ciepłego startu. Predyktor wraca po dwóch kolejnych
przyjętych krokach. Zmiana stanu z zewnątrz unieważnia historię przez licznik
`demag_predictor_invalidation_epoch`, a zmiana materiału lub pola przez
sygnaturę operatora RK. Predyktor nie działa też wtedy, gdy prawa strona LLG
nie dopuszcza ponownego użycia etapu FSAL (`gpu_rk_rhs_allows_fsal_k0_reuse`).

**Kontrola rezyduum.** W etapie RK solve jest przyjmowany, gdy HYPRE zgłasza
zbieżność, a rezyduum podane przez PCG w normie euklidesowej nie przekracza
$\varepsilon_{\mathrm{rtol}}$. PCG iteruje do $0.1\,\varepsilon_{\mathrm{rtol}}$.
Niezależne $\lVert b-Ax\rVert_2$ jest liczone dodatkowo, gdy HYPRE nie zgłasza
zbieżności, gdy zgłoszone rezyduum jest nieskończone, ujemne lub większe od
$\varepsilon_{\mathrm{rtol}}$, oraz pod
`FULLMAG_FEM_DEMAG_STRICT_RESIDUAL_CERT=1`. Pominięta certyfikacja to jedno
mnożenie macierzy i jeden odczyt 16 B na układ.

**Pomiar (2026-12-26, RTX 3080).** Kula $R=50$ nm, P1, $\varepsilon_{\mathrm{rtol}}=10^{-9}$.
Dwie biblioteki FEM z tych samych źródeł różniły się tylko przekazaniem celu
solve. Bariery to wywołania `cudaStreamSynchronize` z `libfullmag_fem`,
uśrednione na krok w całym przebiegu.

| Przebieg, HYPRE | Iteracje PCG na krok, przed → po | Bariery na krok, przed → po |
|---|---|---|
| RK45 adaptacyjny, 98 kroków, 3 odrzucenia na starcie | 272.8 → 240.0 | 15.8 → 3.4 |
| RK45, 44 kroki, 8 odrzuceń wymuszonych w trakcie | 312.0 → 284.1 | 18.7 → 4.1 |
| Relaksacja `llg_overdamped`, 142 kroki, bez odrzuceń | 240.4 → 210.3 | 15.2 → 3.2 |

Ze ścisłą certyfikacją iteracji jest tyle samo co bez niej, a barier tyle co
przedtem: iteracje obniża sam predyktor, a bariery samo pominięcie
certyfikacji. Największe niezależnie policzone rezyduum po solve wyniosło
$10^{-10}$. Końcowe $\mathbf H_{\mathrm d}$ z pierwszego i trzeciego przebiegu
zgadza się z CPU do $7\cdot10^{-10}$ w normie względnej. Dla `cuDSS`, PGBB i NCG
liczniki się nie zmieniły. To pomiar biblioteki deweloperskiej, a nie managed
receipt, więc nie zmienia statusów w sekcji 10.3.

#### Atomowy preflight VRAM pary `(u1, u2)`, `HypreStreamInterop` i certyfikacja `ScaledNormPair`

Ponieważ recepta wykonania (`execution_receipt.cpp::linear_solve_bits_are_consistent`)
zabrania mieszania bitów `FEM_GPU_OPERATOR_DIRECT_SOLVE` i
`FEM_GPU_OPERATOR_PRECONDITIONER`, inicjalizacja GPU FEM/BEM wywołuje
atomowy rezolwer `try_initialize_fem_bem_cudss_pair`, który analizuje obie
macierze przed rozpoczęciem faktoryzacji i sprawdza łączny budżet sekwencyjny:

```{math}
:label: eq-fem-bem-cudss-pair-budget
\max\!\bigl(\hat{M}_{\mathrm{peak},1},\; \hat{M}_{\mathrm{stable},1} + \hat{M}_{\mathrm{peak},2}\bigr) \le B.
```

Gdy oszacowanie przekracza budżet $B$, oba uchwyty analityczne są zwalniane
bez uruchomienia faktoryzacji (`factorization_started = false`): dla jawnego
żądania `cudss` kończy się to twardym błędem, a dla `auto` oba układy
przechodzą wspólnie na ścieżkę HYPRE Krylov z preconditionerem AMG
(`HYPRE_BoomerAMGSetCycleRelaxType(amgraw, 18, 3)` z weryfikacją przez
`gpu_demag_fem_bem_amg_coarse_relax_type`).

W pętli obliczeniowej (`solve_linear_system`) usunięto oba blokujące wywołania
`cudaStreamSynchronize` na układ oraz hostowe `Norml2()` — zastępując je
mostkiem zdarzeń `HypreStreamInterop` (`hypre_wait_for_fullmag` /
`fullmag_wait_for_hypre`). W trybie `cuDSS` rozwiązanie
`solve_demag_cudss_direct` jest przypięte bezpośrednio do
`workspace.stream_interop.hypre_stream`, dzięki czemu następująca po nim
certyfikacja $r=Ax-b$ wykonuje się w tym samym strumieniu bez dodatkowego
zdarzenia. Oba tryby (`cuDSS` i HYPRE Krylov) przechodzą przez wspólny
wieloblokowy certyfikator `certify_gpu_hypre_demag_residual` oparty na
256-blokowej redukcji CUB `fullmag_cuda_demag_validation_norm_pair`
(`ScaledNormPair`: skalowanie Blue/LAPACK bez przepełnienia, niezależne kanały
bez `break;`, deterministyczny fallback stronicowalny pod
`FULLMAG_FEM_FORCE_PAGEABLE_SCALAR_READBACK=1`, 1× `cudaStreamSynchronize` i
16 B D2H na układ, tj. 2 bariery / 32 B łącznie dla $u_1$ i $u_2$):

```{math}
:label: eq-fem-bem-residual-cert
\frac{\lVert K_{\mathrm{neumann}} u_1 - b_1 \rVert_2}{\lVert b_1 \rVert_2} \le \varepsilon_{\mathrm{rtol}},
\qquad
\frac{\lVert K_{\mathrm{dirichlet}} w - b_w \rVert_2}{\lVert b_w \rVert_2} \le \varepsilon_{\mathrm{rtol}},
\qquad
\varepsilon_{\mathrm{solver}} = 0.1\,\varepsilon_{\mathrm{rtol}}.
```

Recovery pola i redukcja energii pozostają w ścieżce device. Funkcja
`compute_device_demag_fem_bem_for_device_stage` emituje wyłącznie bity
`DEMAG_RHS | DEMAG_SOLVE | DEMAG_RECOVERY`, natomiast bit rodziny solvera
liniowego (`DIRECT_SOLVE` albo `PRECONDITIONER`) emituje wyłącznie
`solve_linear_system`. W hot loop nie ma pełnego wektora H2D/D2H ani wywołania
CPU FK. Receipt `device_resident` musi pokrywać wszystkie wymagane maski, mieć
zero fallbacków, zero host-operatorów i zero transferów/synchronizacji
obliczeniowych; przeciwny stan oznacza `NOT VERIFIED`.

(implementation-mapping)=
## 9. Mapa implementacji i własność modułów

| Odpowiedzialność | Plik | Symbol |
|---|---|---|
| typed mesh i topologia | backends/fem/core/fem_mesh.hpp/.cpp | FemMesh, element_topology |
| granica BEM | backends/fem/cpu/mfem/interactions/demag_fem_bem_surface.hpp/.cpp | build_demag_boundary_surface |
| oracle dense i operator hierarchiczny | backends/fem/cpu/mfem/interactions/demag_fem_bem_operator.hpp/.cpp | DenseDemagBemOperator oraz HierarchicalDemagBemOperator::build, apply |
| RHS Neumanna | backends/fem/cpu/mfem/interactions/demag_fem_bem_rhs.hpp/.cpp | prepare_demag_fem_bem_neumann_rhs |
| workspace i gauge | backends/fem/cpu/mfem/interactions/demag_fem_bem_workspace.hpp/.cpp | DemagFemBemWorkspace, initialize_demag_fem_bem_workspace |
| solve liniowy i certyfikacja CPU | backends/fem/cpu/mfem/interactions/demag_fem_bem_linear_solve.hpp/.cpp | solve_demag_fem_bem_sparse_system |
| solve | backends/fem/cpu/mfem/interactions/demag_fem_bem_solve.hpp/.cpp | context_compute_demag_fem_bem |
| wartości brzegowe | backends/fem/cpu/mfem/interactions/demag_fem_bem_boundary_values.* | prepare_demag_fem_bem_dirichlet_rhs, apply_demag_fem_bem_dirichlet_values |
| potencjał | backends/fem/cpu/mfem/interactions/demag_fem_bem_potential.* | potential combine |
| odzysk pola i energia | backends/fem/cpu/mfem/interactions/demag_poisson_recovery.*, demag_fem_bem_energy.* | H_demag, E_d |
| operator GPU i Hypre | backends/fem/gpu/cuda/demag_fem_bem/fem_bem.* | GpuDemagFemBemWorkspace, device FK apply |
| provenance ABI | native/include/fullmag_fem.h, backends/fem/src/api.cpp, crates/fullmag-fem-sys | fullmag_fem_backend_demag_fem_bem_provenance_v1 |
| kontrakt testowy | backends/fem/tests/demag_fem_bem_contract.cpp | fem_demag_fem_bem_contract |

Operator FK nie dodaje nowej fizyki do Context ani mfem_bridge.cpp.
Poisson, FK CPU i przyszłe lane’y GPU współdzielą tylko kontrakt fizyczny;
realizacje MFEM/CUDA pozostają osobne.

(validation)=
## 10. Plan i dowód walidacji

### 10.1. Testy źródłowe i kontraktowe

Kanoniczny target sprawdza kompilację i uruchamia:

```text
just --shell 'C:\Program Files\Git\bin\bash.exe' --shell-arg -lc verify-fem-demag-poisson-contract-focused
```

fem_demag_fem_bem_contract musi obejmować granicę kompletną, fasety
niepoprawne, nie-manifold, skalowanie, typy/CSR, gauge wielu składowych,
zgodność dense-oracle z hierarchią i brak alokacji per `apply`. Osobny target
GPU sprawdza upload, prawidłowe true-DOF mapowanie i device apply. Istniejące
testy energii, skończoności macierzy i własności modułów pozostają aktywne.

### 10.2. Walidacja fizyczna

Wymagane są niezależne artefakty dla:

- jednorodnej kuli — czynnik demagnetyzacji i zbieżność;
- elipsoidy — czynniki Osborna i suma osi;
- prostopadłościanu/filmu i pręta — kierunkowa zależność pola;
- siatek o rosnącej rozdzielczości oraz przeskalowanych geometrii;
- dwóch rozspojonych ciał — niezależność gauge;
- pochodnej kierunkowej energii względem pola;
- porównania z Poisson-airbox, FDM i zewnętrznym fixture Tetmag po ustaleniu
  identycznej geometrii, magnetyzacji, jednostek i scope.

Aktualny skrypt tests/fem_demag_validation/fem_bem_body_validation.py jest
przygotowany do serii sferycznej, ale istniejący CSV zawiera NaN; dopóki
świeży managed receipt nie zawiera skończonych wyników, status wynosi
NOT VERIFIED.

### 10.3. Macierz lane’ów

| Lane | Implementacja | Walidacja runtime | Status |
|---|---|---|---|
| FEM CPU + tet4 + P1 + hierarchia H2 | kod, kontrakt i metryki BEM | wymagany managed receipt | implemented, physics NOT VERIFIED |
| FEM CPU + all-tet/P2 Poisson accuracy | osobny planner contract | brak świeżego artefaktu filmu | NOT VERIFIED |
| FEM GPU strict/device-resident FK | osobny CUDA/Hypre operator i receipt | brak świeżego artefaktu filmu | implemented, physics NOT VERIFIED |
| H2/FMM lub skalowalny BEM | H2 zaimplementowany; FMM poza zakresem | brak świeżego artefaktu filmu | H2 source-verified, runtime NOT VERIFIED |

Przejście do physics_validated lub production_qualified wymaga źródłowej
tożsamości, managed receipt, artefaktu, validatora i pełnego scope. Test
kompilacji ani dowód, że istnieje funkcja build, nie jest takim przejściem.

(limitations)=
## 11. Ograniczenia i prace odroczone

- dense BEM nie skaluje się do dużych powierzchni; limit chroni pamięć, ale nie
  jest benchmarkiem produkcyjnego rozmiaru;
- CPU H2 i GPU device-resident FK mają implementację oraz kontrakt źródłowy,
  ale capability/production qualification wymaga nadal świeżego managed
  receiptu i artefaktu filmu; FMM pozostaje poza zakresem;
- dopasowanie pojedynczego wyniku filmu 500 x 500 x 10 nm nie rozstrzyga, czy
  przyczyną rozbieżności jest rząd P1, topologia piramid, grading, granica czy
  błąd energii;
- mieszany Poisson P1 pozostaje wspieranym kontraktem topology-specific, a
  niezależny profil P2 wymaga all-tet; nie wolno mieszać tych statusów;
- brak aktualnego artefaktu lub nieudany runtime oznacza NOT VERIFIED, nie
  „prawdopodobnie poprawne”;
- dla celu solve „etap RK” tor GPU z HYPRE Krylov przyjmuje rezyduum zgłoszone
  przez solver (norma euklidesowa, próg $0.1\,\varepsilon_{\mathrm{rtol}}$), a
  niezależne $\lVert b-Ax\rVert_2$ liczy przy odświeżaniu obserwabli, w oracle
  walidacji i pod `FULLMAG_FEM_DEMAG_STRICT_RESIDUAL_CERT=1` (sekcja 8.5). GPU
  nie ma restartów z bieżącego przybliżenia, które stosuje CPU;
- granica rezyduum w normie euklidesowej nie ogranicza błędu pola w każdym
  węźle. Zgodność pola przyjętego z odświeżonym ({eq}`eq-fem-bem-refresh-accept`)
  dowodzi powtarzalności obliczenia w tym samym stanie, a nie dokładności
  punktowej. Dokładność względem CPU i cuDSS wymaga osobnego porównania, a dla
  wyższej dokładności punktowej należy zmniejszyć $\varepsilon_{\mathrm{rtol}}$.

Odroczone są: analityczny error bound i adaptacja hierarchii, FMM,
automatyczny wybór rzędu, większa macierz filmu oraz pełna kwalifikacja filmu
na managed CPU i GPU.

(scientific-bibliography)=
## 12. Bibliografia naukowa

1. A. A. Fredkin i T. R. Koehler, A boundary element solution for
   micromagnetic problems, IEEE Transactions on Magnetics 23 (1987),
   3385–3387, DOI: 10.1109/TMAG.1987.1065289.
2. J. A. Osborn, Demagnetizing factors of the general ellipsoid, Physical
   Review 67 (1945), 351–357, DOI: 10.1103/PhysRev.67.351.
3. R. Hertel, Tetmag, zewnętrzny fixture porównawczy w
   external_solvers/tetmag; kod nie jest źródłem implementacji Fullmag.

(source-code-index)=
## 13. Indeks źródeł

| Plik | Symbol | Odpowiedzialność |
|---|---|---|
| packages/fullmag-py/src/fullmag/model/energy.py | class Demag | publiczny wybór modelu i aliasu realization |
| crates/fullmag-ir/src/plan.rs | enum ResolvedFemDemagIR | kanoniczna realizacja resolved |
| crates/fullmag-plan/src/fem.rs | validate_fem_demag_accuracy_contract | fail-closed profil all-tet/P2 Poisson |
| backends/fem/cpu/mfem/interactions/demag_fem_bem_surface.cpp | build_demag_boundary_surface | typed TET4 i watertight boundary |
| backends/fem/cpu/mfem/interactions/demag_fem_bem_operator.hpp/.cpp | class DenseDemagBemOperator, HierarchicalDemagBemOperator | dense oracle, hierarchia H2 i limit budżetu |
| backends/fem/cpu/mfem/interactions/demag_fem_bem_workspace.cpp | initialize_demag_fem_bem_workspace | przestrzeń P1 i wielokrotny gauge |
| backends/fem/cpu/mfem/interactions/demag_fem_bem_rhs.cpp | prepare_demag_fem_bem_neumann_rhs | zerowanie gauge w RHS |
| backends/fem/cpu/mfem/interactions/demag_fem_bem_linear_solve.cpp | solve_demag_fem_bem_sparse_system | solve CPU, norma stopu, restarty i certyfikacja rezyduum |
| backends/fem/cpu/mfem/interactions/demag_fem_bem_linear_solve.cpp | initial_guess_is_converged | kryterium przyjęcia zapisanego rozwiązania CPU przy odświeżaniu niezmienionego stanu |
| backends/fem/cpu/mfem/runtime/snapshot.cpp | context_snapshot_stats_mfem | migawka pól w bieżącym stanie, z jawną zgodą na zachowanie zbieżnego rozwiązania |
| backends/fem/cpu/mfem/interactions/demag_fem_bem_boundary_values.cpp | prepare_demag_fem_bem_dirichlet_rhs | lift wartości brzegowych i RHS $u_2$ |
| backends/fem/cpu/mfem/interactions/demag_fem_bem_potential.cpp | combine_demag_fem_bem_total_potential | suma potencjałów u1 i u2 |
| backends/fem/cpu/mfem/interactions/demag_fem_bem_energy.cpp | demag_fem_bem_energy_from_field | energia demagnetyzacji |
| backends/fem/gpu/cuda/demag_fem_bem/fem_bem_kernels.cu | fullmag_cuda_fem_bem_build_dirichlet_rhs | RHS układu z liftem: $-(Kg)_i$ we wnętrzu, zero na $\Gamma$ |
| backends/fem/gpu/cuda/demag_fem_bem/fem_bem_kernels.cu | fullmag_cuda_fem_bem_combine_potentials | suma $u_1+w+g$ na urządzeniu |
| backends/fem/gpu/cuda/demag_fem_bem/fem_bem.cpp | gpu_demag_fem_bem_initialize | inicjalizacja GPU FK, `HypreStreamInterop`, `validation_scratch` i atomowy preflight pary `cuDSS` |
| backends/fem/gpu/cuda/demag_fem_bem/fem_bem.cpp | configure_amg | konfiguracja i weryfikacja `HYPRE_BoomerAMGSetCycleRelaxType(amgraw, 18, 3)` dla $u_1$ i $u_2$ |
| backends/fem/gpu/cuda/demag_fem_bem/fem_bem.cpp | solve_linear_system | mostek `HypreStreamInterop`, `solve_demag_cudss_direct` na `hypre_stream`, wspólna certyfikacja i warunkowe bity recepty |
| backends/fem/gpu/cuda/demag_fem_bem/fem_bem.cpp | demag_initial_guess_is_converged | kryterium przyjęcia przybliżenia początkowego przy odświeżaniu niezmienionego stanu |
| backends/fem/gpu/cuda/integrators/rk/rk_snapshot.cu | gpu_rk_snapshot_current_state | odświeżenie pól w bieżącym stanie ze zgodą na przyjęcie zbieżnego przybliżenia |
| backends/fem/gpu/cuda/integrators/rk/rk_demag_dispatch.cu | gpu_rk_compute_demag_for_device_stage_with_request | Przekazanie celu solve, czasu etapu i kroku do toru FK; wywołania bez czasu etapu pozostają certyfikowanym odświeżeniem. |
| backends/fem/gpu/cuda/demag_fem_bem/fem_bem.cpp | compute_device_demag_fem_bem_for_device_stage | pełny krok device-resident FK ($u_1 \to \text{BEM} \to u_2 \to \mathbf H_\mathrm{demag}, E_\mathrm d$) bez nadmiarowego bitu `PRECONDITIONER` |
| backends/fem/gpu/cuda/demag_poisson/cudss_direct_solver.hpp | try_initialize_fem_bem_cudss_pair | atomowy dwuczynnikowy preflight VRAM pary `(u1, u2)` dla macierzy SPD |
| backends/fem/gpu/cuda/demag_poisson/hypre_residual_certification.cpp | certify_gpu_hypre_demag_residual | wspólna certyfikacja rezyduum $Ax-b$ na `hypre_stream` z zachowaniem sticky błędów HYPRE |
| backends/fem/gpu/cuda/demag_poisson/demag_kernels.cu | fullmag_cuda_demag_validation_norm_pair | wieloblokowa redukcja pary norm `ScaledNormPair` (256 bloków CUB, 1× sync, 16 B D2H) |
| backends/fem/tests/demag_fem_bem_contract.cpp | main | wykonywalny kontrakt testowy CPU |
| backends/fem/tests/demag_fem_bem_gpu_contract.cpp | main | kontrakt źródłowy i bramka runtime GPU FK (AMG `relax_type=18`, 2× sync / 32 B, `cuDSS`/fallback) |

- backends/fem/cpu/mfem/interactions/demag_fem_bem_surface.cpp — rekordy
  ścian, orientacja, mapowanie węzłów i kontrola zamknięcia;
- backends/fem/cpu/mfem/interactions/demag_fem_bem_operator.cpp — kąty
  bryłowe, wagi Lindholma, dense oracle, hierarchia H2, apply i limity pamięci;
- backends/fem/gpu/cuda/demag_fem_bem/fem_bem.cpp — device-resident FK,
  spłaszczone bloki near/far i upload operatora;
- backends/fem/gpu/cuda/demag_fem_bem/fem_bem_kernels.cu — kernel near/far
  oraz mapa scalar true DOF;
- native/include/fullmag_fem.h oraz backends/fem/src/api.cpp — ABI
  provenance operatora CPU/GPU;
- backends/fem/cpu/mfem/interactions/demag_fem_bem_workspace.cpp — MFEM P1,
  workspace, operatory Neumanna/Dirichleta i gauge;
- backends/fem/cpu/mfem/interactions/demag_fem_bem_rhs.cpp — transformacja
  RHS i zerowanie gauge;
- backends/fem/cpu/mfem/interactions/demag_fem_bem_solve.cpp — kolejność
  u1 → BEM → u2 → pole → energia;
- crates/fullmag-ir/src/plan.rs — requested/resolved demag IR;
- crates/fullmag-plan/src/fem.rs — planner i
  validate_fem_demag_accuracy_contract;
- backends/fem/tests/demag_fem_bem_contract.cpp — executable contract gate;
- tests/fem_demag_validation/fem_bem_body_validation.py — fizyczny producer,
  obecnie bez aktualnego skończonego receipt.

## 14. Checklist kompletności

- [x] problem fizyczny i rozdział od Poisson–Robin;
- [x] równania, znaki, jednostki SI i energia;
- [x] założenia, zakres P1/TET4 i ograniczenia;
- [x] Python DSL, ProblemIR, planner i round-trip;
- [x] realizacja dyskretna, ownership i semantyka błędów;
- [x] osobne lane’y CPU, GPU, P2 i hierarchiczny H2/FMM z jawnym statusem
  implementacji oraz walidacji;
- [x] plan walidacji i statusy bez nieuprawnionej promocji;
- [x] bibliografia i source index;
- [x] machine-readable source map.
