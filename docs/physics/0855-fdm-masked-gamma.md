# Magnetyzm FDM. Mody własne w punkcie Γ dla komórki z otworem

(problem-statement)=
## Domeny i cel

Rozważamy pojedynczy materiał ferromagnetyczny w prostopadłościennych komórkach
tej samej wielkości. Maska może wyłączać komórki. Celem jest obliczenie
najniższych dodatnich częstotliwości i zespolonych profili w stanie równowagi.
W punkcie $\Gamma$ pola zaburzeń powtarzają się po translacji o okres sieci
w osiach $x,y$. Wewnątrz okresu mogą zmieniać amplitudę, fazę i kierunek.
Wzdłuż $z$ warstwa ma swobodne powierzchnie.

To narzędzie referencyjne do analizy wyniku relaksacji. Zachowuje konwencję
[0852](0852-fdm-linear-bloch-slab-eigensolver.md) i stosuje tensor
Newella z obrazami z planu czasowego. Ma mierzyć również mody o zerowej
średniej przestrzennej. Widmo odpowiedzi na jednorodny impuls może je pomijać.

(governing-equations)=
## Linearyzacja w przestrzeni stycznej

Stosujemy pola wyrażone w teslach. $D$ jest liniową częścią pola.
Dla każdego aktywnego woksela wymiana uwzględnia wyłącznie aktywnych
sąsiadów połączonych ścianą, z zawijaniem indeksów na brzegach okresu.

```{math}
:label: masked-gamma-field
(Du)_i = \frac{2A}{M_s}\sum_{j\in\mathcal N_i}
\frac{u_j-u_i}{h_{ij}^2}-\mu_0 M_s\sum_j N_{ij} u_j,
\qquad B_i=B_a+(Dm)_i,\qquad
\tau=\max_i\|m_i\times B_i\|_2.
```

Na każdym aktywnym wokselu $E$ ma dwie ortonormalne kolumny. Druga
jest iloczynem wektorowym magnetyzacji z pierwszą. Wszystkie aktywne komórki
mają równe wagi magnetyczne. Krzywizna więzu jednostkowej długości daje
pierwszy wyraz sztywności. Stałe pole zewnętrzne wchodzi tylko przez ten wyraz.

```{math}
:label: masked-gamma-stiffness
(Kq)_i=(m_i\cdot B_i)q_i-E_i^\mathsf T(D E q)_i,\qquad
J_i=\begin{pmatrix}0&-1\\1&0\end{pmatrix},\qquad \delta m=E q.
```

Dla fazy $\exp(+\mathrm i\omega t)$ i dodatniej stałej żyromagnetycznej
równanie Landaua i Lifshitza bez strat oraz jego odwrócona postać mają formę

```{math}
:label: masked-gamma-modes
JKq=\mathrm i b q,\qquad b=\frac{\mu_0\omega}{\gamma_0},
\qquad K^{-1}Jq=\frac{\mathrm i}{b}q,\qquad
f=\frac{\omega}{2\pi},\quad
r=\frac{\|JKq-\mathrm i b q\|_2}{b\|q\|_2}.
```

Wynika to z $J^2=-I$. Wartości o największym module w problemie
odwróconym odpowiadają najniższym częstotliwościom. Dla każdej dodatniej
częstotliwości sprawdzamy residuum pierwotnego równania, bez odwracania.

## Wykres liniowy w punkcie Γ

Dla jednorodnego pola próbnego wzdłuż $y$ sumujemy amplitudy zespolone przed
podniesieniem do kwadratu. Względne udziały poszczególnych modów nie są
rozkładem prawdopodobieństwa. W celu prezentacji widma dyskretnego
każdej częstotliwości przypisujemy profil Lorentza z jednostkowym maksimum.

```{math}
:label: masked-gamma-line
W_\nu=\frac{|\sum_i\delta m_{\nu,i,y}|^2}
{N_\mathrm{a}\sum_i\|\delta m_{\nu,i}\|^2},\qquad
S(f)=\sum_\nu\frac{W_\nu}{1+4(f-f_\nu)^2/\Delta f^2}.
```

Pełna szerokość każdego składnika w połowie maksimum wynosi 40 MHz.
Jest to wybór graficzny. W pobliżu sąsiadujących modów maksimum sumy
może się przesunąć. Częstotliwości własne odczytujemy z tabeli modów.
Krzywa $S$ nie modeluje absorpcji mocy ani strat Gilberta.

(symbols-and-si-units)=
## Symbole i jednostki SI

| Symbol | Znaczenie | Jednostka |
|---|---|---|
| $i,j$ | Indeksy komórek magnetycznych | $1$ |
| $u$ | Pole próbne | $1$ |
| $A$ | Sztywność wymiany | $\mathrm{J/m}$ |
| $M_s$ | Magnetyzacja nasycenia | $\mathrm{A/m}$ |
| $\mu_0$ | Przenikalność próżni | $\mathrm{N/A^2}$ |
| $\mathcal N_i$ | Zbiór sąsiednich komórek | $1$ |
| $h_{ij}$ | Odległość środków sąsiadów przez wspólną ścianę | $\mathrm m$ |
| $N_{ij}$ | Uśredniony tensor demagnetyzacji z obrazami | $1$ |
| $D$ | Pochodna pola po magnetyzacji zredukowanej | $\mathrm T$ |
| $m$ | Jednostkowa magnetyzacja równowagowa | $1$ |
| $B_a$ | Jednorodne pole przyłożone | $\mathrm T$ |
| $B_i$ | Lokalne pole efektywne pomnożone przez przenikalność próżni | $\mathrm T$ |
| $\tau$ | Maksymalna norma momentu pola | $\mathrm T$ |
| $E$ | Baza styczna | $1$ |
| $K$ | Sztywność na płaszczyznach stycznych | $\mathrm T$ |
| $J$ | Obrót styczny o kąt prosty | $1$ |
| $I$ | Identyczność styczna | $1$ |
| $q$ | Zespolony wektor styczny | $1$ |
| $\delta m$ | Zespolony profil kartezjański | $1$ |
| $\mathrm i$ | Jednostka urojona | $1$ |
| $b$ | Częstość przeliczona na pole | $\mathrm T$ |
| $\gamma_0$ | Dodatni współczynnik żyromagnetyczny dla pola H | $\mathrm{m/(A\,s)}$ |
| $\omega$ | Częstość kołowa | $\mathrm{rad/s}$ |
| $t$ | Czas | $\mathrm s$ |
| $f$ | Częstotliwość | $\mathrm{Hz}$ |
| $r$ | Względne residuum | $1$ |
| $\nu$ | Numer modu | $1$ |
| $N_\mathrm{a}$ | Liczba komórek magnetycznych | $1$ |
| $W_\nu$ | Udział jednorodnej składowej w osi y | $1$ |
| $f_\nu$ | Częstotliwość własna modu | $\mathrm{Hz}$ |
| $\Delta f$ | Pełna szerokość w połowie maksimum | $\mathrm{Hz}$ |
| $S$ | Suma poszerzonych linii | $1$ |

(assumptions-and-validity)=
## Warunki stosowalności

Otwór jest reprezentowany schodkowo. Nie ma oddziaływań z komórkami
niemagnetycznymi przez wymianę. Demagnetyzacja obejmuje także oddziaływania
przez otwór. Suma obrazów jest obcięta symetrycznie, z osobną kontrolą
nieparzystych składowych dla opóźnień równych połowie parzystego okresu.
Zgodnie z jądrem FDM w odległości od 40 największych wymiarów komórki
używamy pola dipola punktowego, bliżej całki po objętościach prostopadłościanów.
Tę granicę uzasadnia rozwinięcie multipolowe. Dla centrosymetrycznych komórek
wyraz liniowy znika, a pierwsza poprawka względna do skali dipolowej jest
rzędu kwadratu ilorazu rozmiaru komórki i odległości. Względny błąd składowej
bliskiej zeru może być większy. Krok siatki, liczba obrazów i minimum lokalne
są źródłami niepewności niezależnymi od residuum algebraicznego.

(python-api)=
## Skrypt i obliczenie referencyjne

Najpierw uruchom skrypt `py_gamma_d100_g5.py` z katalogu
`examples/validation/fdm_antidot_gamma`. Wymaga FDM CUDA FP64.
Następnie w katalogu przykładu uruchom
`python3 solve_gamma.py /ścieżka/py_gamma_d100_g5.zarr /ścieżka/wyniki --count 32`.
Analiza na CPU wymaga NumPy, SciPy od 1.12 i Zarr 2. Skrypt odczytuje
`artifacts/relax.zarr` oraz końcową magnetyzację i metadane Fullmaga.
Wzorzec etapów pochodzi z
`tests/standard_problems/mumag/sp4/fem/scenarios/relax_projected_gradient_bb.py`.
Ten przykład jest wewnętrzną procedurą walidacyjną. Nie dodaje parametrów DSL.

```python
"""Permalloy antidot array. Static state for the conservative Gamma calculation."""

# %% Execution and SI inputs
import math
import fullmag as fm

study = fm.study("py_gamma_d100_g5")
study.engine("fdm")
study.device("gpu", precision="double")
study.mode("strict")
study.interactive(False)

period = 500e-9
thickness = 20e-9
diameter = 100e-9
pitch = 5e-9
angle = math.radians(0.001)
bias = (0.05 * math.cos(angle), 0.05 * math.sin(angle), 0.0)
size = (period, period, thickness)
study.universe(mode="manual", size=size, center=(0., 0., 0.), padding=(0., 0., 0.))
study.cell(pitch, pitch, pitch)
study.pbc(x=True, y=True, z=False, demag="truncated_images", images=(16, 16, 0))
study.boundary_correction("none")

# %% A cylindrical void with free exchange boundaries
hole = fm.Cylinder(radius=diameter / 2, height=thickness)
film = study.geometry(fm.Box(size=size) - hole, name="Permalloy", object_id="py")
film.Ms = 800e3
film.Aex = 13e-12
film.alpha = 0.01
film.m = fm.init.UniformMagnetization((math.cos(angle), math.sin(angle), 0.0))
study.exchange()
study.demag()
study.b_ext(*bias)
study.solver(gamma=2.211e5)

# %% Save the field components for a check of the linearized operator
relax = study.stages.add_relax(
    stage_id="relax", algorithm="projected_gradient_bb", tolT=1e-7, max_steps=20000,
)
relax.autosave(fm.StageAutosave(
    target="relax", format="zarr",
    table=fm.TableAutosave(
        every_steps=10,
        quantities=["step", "mx", "my", "mz", "E_total", "max_torque_T"],
    ),
    fields=[fm.FieldAutosave(key, every_steps=500) for key in ("m", "H_demag", "H_ex", "H_eff")],
))
```

(problem-ir)=
## ProblemIR i pochodzenie

`study.engine("fdm")` oraz `study.device("gpu", precision="double")`
określają rodzinę i politykę wykonania relaksacji. `study.cell` i `study.universe`
wyznaczają siatkę. Różnica brył określa maskę. `film.Ms` i `film.Aex` opisują
materiał. `study.pbc` przekazuje osie, model demagnetyzacji i liczbę obrazów.
`study.exchange`, `study.demag` oraz `study.b_ext` rejestrują oddziaływania.
`study.solver` określa stałą żyromagnetyczną, a `add_relax` konfiguruje
minimalizację i zapis pól. W obliczeniu przyjęto sześcienne komórki o boku 5 nm i otwór walcowy
o średnicy 100 nm przechodzący przez środek warstwy. Walidator rozpoznaje również
wcześniejszą maskę kontrolną o średnicy 200 nm na podstawie wszystkich wokseli. Pole o indukcji
50 mT odchylono od dodatniej osi $x$ ku dodatniej osi $y$ o 0,001°.
Wybór 16 obrazów w każdym kierunku każdej osi okresowej daje 1089
przesunięć razem z komórką pierwotną. Obliczenie wymaga potwierdzenia
jądra `tensor_fft_newell_periodic_xy_centered` w proweniencji GPU.
Wynik obliczenia modalnego jest osobnym artefaktem
analizy poza ProblemIR. Brak zmian planera, sesji i etapu `add_eigenmodes`.

(round-trip-and-failure-semantics)=
## Odtwarzanie i odrzucenia

Zachować wejście, Zarr relaksacji, informację o żądanym urządzeniu
(requested intent), faktycznym silniku relaksacji (resolved execution) i
wersji skryptu analizy. Przebieg analizy wymaga jawnego wywołania na CPU.
Błędy walidacji (validation errors) obejmują niewłaściwy stan, niezgodność pól,
brak zbieżności i nadmierne residua. Kombinacje poza zakresem
(unsupported combinations) obejmują tłumienie dynamiczne, DMI, anizotropię,
korektę objętościową krawędzi, zmienny materiał i niezerowy wektor Blocha.

(discrete-realization)=
## Realizacja dyskretna

| Rodzina | Urządzenie | Zakres |
|---|---|---|
| FDM | CPU | Referencyjna analiza liniowa w FP64 z zespolonymi profilami. |
| FDM | GPU | Relaksacja PG-BB w FP64. Brak diagonalizacji CUDA w tym narzędziu. |
| FEM | CPU | Poza zakresem. Siatka elementów wymaga innej metryki. |
| FEM | GPU | Poza zakresem. Brak operatora FDM na elementach. |

Splot FFT jest kołowy w płaszczyźnie i dopełniony zerami w pionie.
Przechowujemy dwa stopnie swobody na aktywną komórkę. Odwrócenie
dodatniej sztywności wykonuje metoda gradientów sprzężonych. Wstępne
uwarunkowanie stosuje odwrotność ujemnego operatora wymiany pełnej warstwy
z przesunięciem o $0{,}25\,\mathrm T$. Widmo obliczamy przez FFT w płaszczyźnie
i transformatę kosinusową typu II po grubości. Dopełnienie otworu zerami
oraz ograniczenie odwrotności do maski zachowują dodatnią określoność.
Otwór zachowuje swobodne ściany w każdym zastosowaniu sztywności. Arnoldi
oblicza pary sprzężone. Profil normujemy w normie euklidesowej i ustalamy
fazę jego największej składowej. Zera poza maską pozostają zerami.

W pliku `modes.npz` kolejność osi to mod, $z,y,x$ i składowa kartezjańska.
Plik `spectrum.csv` podaje częstotliwości w GHz, residua oraz dwa udziały
w procentach. Jednorodną składową $y$ charakteryzuje kwadrat modułu sumy
zespolonych składowych $y$ podzielony przez liczbę aktywnych komórek
i sumę kwadratów norm profilu. Ta miara zależy od symetrii i polaryzacji
modu. Do wyznaczenia mocy absorpcji potrzebna byłaby odpowiedź z tłumieniem.
Plik `gamma_line.csv` zawiera linię widma w GHz i procentach, do wczytania
w Control Room przez Analyze Studio → Time & Tables. Częstotliwości próbkowania
obejmują także obliczone częstotliwości własne.
Druga miara to część sumy kwadratów norm w pierścieniu do 25 nm od
krawędzi otworu. Plik `verification.json` zapisuje m.in. porównanie pól z GPU,
liczbę kroków oraz identyfikatory źródeł relaksacji.

(implementation-mapping)=
## Odpowiedzialność

Funkcja `periodic_tensor` odtwarza konwencję przesunięć i obrazów
`try_compute_periodic_xy_newell_kernels_with_pz`. `GammaOperator`
buduje sztywność. Funkcja `solve_modes` oblicza mody i residua.

(validation)=
## Weryfikacja

Sprawdzić tensor względem niezależnej całki, częstotliwość jednorodnego
filmu względem wzoru Kittela dla tego samego obcięcia obrazów oraz najniższe
wartości własne względem małej gęstej macierzy z maską. Dla wyniku GPU
sprawdzić pole wymiany, demagnetyzujące, równowagę, styczność i residua
pierwotnego równania. Odrzucić stan z niedodatnią wykrytą krzywizną.
Weryfikacja obejmuje następujące warunki.

- Ta sama końcowa klatka w Zarr i `m_final.json`, zgodna maska i PBC.
- Błąd bezwzględny każdej składowej pola poniżej lub równy $10^{-9}\,\mathrm T$.
- Moment równowagowy co najwyżej $10^{-7}\,\mathrm T$ dla tej próbki.
- Residuum każdego modu co najwyżej $10^{-7}$, błąd styczności do $10^{-10}$.
- Przejście testów `test_gamma.py` z porównaniem kwadratury objętościowej,
  jednorodnej warstwy, gęstej macierzy z otworem oraz odrzucenia siodła.

(limitations)=
## Ograniczenia

Wynik stanowi próbkę dolnej części widma. Oszacowanie najmniejszej krzywizny
iteracją nie jest ścisłym certyfikatem dodatniości. Nie ma śledzenia gałęzi,
automatycznej kwalifikacji ani estymacji szerokości linii. Zbieżność względem
siatki i niezależna kwalifikacja urządzeń wymagają osobnych prób.

(scientific-bibliography)=
## Literatura

- A. J. Newell, W. Williams, D. J. Dunlop, *A generalization of the demagnetizing tensor for nonuniform magnetization*, JGR 98 (1993), 9551–9555.
- R. B. Lehoucq, D. C. Sorensen, C. Yang, *ARPACK Users' Guide*, SIAM (1998).
- [0852, liniowe zagadnienie styczne FDM](0852-fdm-linear-bloch-slab-eigensolver.md).

(source-code-index)=
## Indeks źródeł

| Ścieżka | Symbol | Odpowiedzialność |
|---|---|---|
| `crates/fullmag-fdm-demag/src/newell.rs` | `try_compute_periodic_xy_newell_kernels_with_pz` | Obrazy w płaszczyźnie i otwarta oś z |
| `crates/fullmag-plan/src/fdm.rs` | `plan_fdm_bloch_slab_eigen` | Ograniczenia istniejącego etapu |
| `examples/validation/fdm_antidot_gamma/solve_gamma.py` | `periodic_tensor` | Tensor FFT |
| `examples/validation/fdm_antidot_gamma/solve_gamma.py` | `class GammaOperator` | Sztywność i pola |
| `examples/validation/fdm_antidot_gamma/solve_gamma.py` | `solve_modes` | Widmo i mody |
| `scripts/verify_fdm_multilayer_independent_oracle.py` | `independent_newell_tensor` | Całka dla pary komórek |
| `examples/validation/fdm_antidot_gamma/solve_gamma.py` | `exchange_matrix` | Wymiana z maską |
| `examples/validation/fdm_antidot_gamma/solve_gamma.py` | `read_equilibrium` | Kontrola klatki i pól końcowych |
| `examples/validation/fdm_antidot_gamma/solve_gamma.py` | `film_preconditioner` | Wstępne uwarunkowanie |
| `examples/validation/fdm_antidot_gamma/solve_gamma.py` | `write_outputs` | Profile, widmo i udziały |
| `examples/validation/fdm_antidot_gamma/solve_gamma.py` | `spectrum_line` | Linia widma do analizy tabelarycznej |
