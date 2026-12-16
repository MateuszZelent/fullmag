# Fale spinowe w paskach magnetycznych. Metoda macierzy dynamicznej Blocha

(problem-statement)=
## Model filmu

Badamy małe, swobodne drgania okresowej tekstury w filmie o otwartych
powierzchniach z. Komórka ma pełny okres magnetyczny w x, jest niezmienna
w y i składa się z warstw o jednorodnej grubości komórki. Warunek Blocha
dotyczy perturbacji. Stan statyczny ma zerową fazę na szwie. Jest to
rozszerzenie [operatora warstwowego](0846-fdm-bloch-spectral-foundation.md)
i [linearyzacji](0852-fdm-linear-bloch-slab-eigensolver.md) na tekstury.

(governing-equations)=
## Równowaga i dynamika

Dla ustalonej długości komórki szukamy stacjonarnej magnetyzacji o jednostkowej
długości. Dla optymalizacji okresu porównujemy energię na jednostkę powierzchni
po ponownej relaksacji dla każdego okresu. Stosujemy ten sam funkcjonał w
relaksacji i przy różniczkowaniu. Źródła to wymiana, pole jednorodne, anizotropia
jednoosiowa, międzyfazowe DMI z normalną +z i demagnetyzacja. Między sąsiednimi
warstwami różnych obiektów można włączyć
[energię międzywarstwową](0104-material-regions-parameter-fields-and-interface-couplings.md#material-rkky-energy)
w miejsce bezpośredniej wymiany przez tę granicę.

```{math}
:label: bdmm-static
\mathbf H_i=-\frac{1}{\mu_0 M_{s,i} V_i}\frac{\partial E}{\partial\mathbf m_i},
\qquad r=\max_i\Vert\mathbf m_{0,i}\times\mathbf H_{0,i}\Vert.
```

Sprzężenie powierzchniowe obejmuje liniowy i kwadratowy człon energii.
Wariacja pola musi uwzględnić również zmianę współczynnika $J_1+2J_2s$.

```{math}
:label: bdmm-iec
s=\mathbf m_1\cdot\mathbf m_2,\qquad E_{\rm IEC}/S=-J_1s-J_2s^2.
```

Dwie lokalne współrzędne styczne tworzą obwiednię. Wybieramy prawoskrętną
bazę, okresową w x. Fazę nakładamy dokładnie raz na pole kartezjańskie.

```{math}
:label: bdmm-bloch
\Lambda=N_x\Delta x,\quad G=2\pi/\Lambda,\quad k_n=q_x+nG,\qquad
\delta\mathbf m=\Re\left[e^{i\omega t-iq_y y}\sum_n
\mathbf c_n(z)e^{-ik_n x}\right],\qquad
\mathbf m_0\cdot\delta\mathbf m=0.
```

Wymiana w płaszczyźnie ma symbol różnicowy z noty 0846. Dla warstw
stosujemy jej tensor Greena do kartezjańskiej amplitudy magnetyzacji
w każdej harmonicznej. Zmienna lokalna baza i pole statyczne mieszają
harmoniczne. Statyka przy zerowym q nadal zawiera harmoniczne niezerowe.

```{math}
:label: bdmm-kernel
\widehat{\delta\mathbf H}_{d,n,i}=
-\sum_j\widetilde{\mathsf N}_{ij}(k_n,q_y)\widehat{M_s\delta\mathbf m}_{n,j},
\qquad
D(k)=-4\sin^2(k\Delta x/2)/\Delta x^2 .
```

Nie pomijamy krzywizny ograniczenia długości spinu. Metryka energii
uwzględnia moment magnetyczny każdej komórki. Przez P oznaczamy bazę
próbną w zważonych współrzędnych stycznych, pełną lub ograniczoną
do wybranych harmonicznych i profili grubościowych. Dla zerowego tłumienia

```{math}
:label: bdmm-pencil
K=W^{1/2}\left[\operatorname{diag}(\mathbf m_0\cdot\mathbf H_0)
-T^\dagger\delta\mathbf H_{q}T\right]W^{-1/2},\quad
W_i=M_{s,i}V_i,\qquad
\gamma_0 J P^\dagger K P v=i\omega v,\quad f=\omega/(2\pi).
```

Przy dodatniej sztywności stosujemy hermitowską redukcję żyroskopową.
W przypadku osobliwym nie dodajemy sztucznego pola. Oddzielamy jądro
sztywności od niestabilności i mierzymy residuum w oryginalnym równaniu.
Kandydat na mod translacyjny ma profil pochodnej tekstury po x.
Dyskretyzacja i pinning mogą otworzyć szczelinę. Rozstrzyga zbieżność.

```{math}
:label: bdmm-weights
I_{a,n}^{\mathrm{coh}}=\left|\sum_j w_j c_{a,n,j}\right|^2,\qquad
I_{a,n}^{\mathrm{inc}}=\sum_j w_j|c_{a,n,j}|^2,\qquad
\sum_jw_j=1.
```

Przy $\sum_{x,j}|u(x,j)|^2=1$ współczynniki $c_n$ liczymy przez
nieznormalizowaną odwrotną FFT obwiedni $u$ pomnożoną przez
$\sqrt{N_z/N_x}$. Domyślnie $w_j=1/N_z$, więc suma wag niekoherentnych
po harmonicznych i składowych wynosi jeden. Dla parzystego $N_x$ pojedynczy
koszyk Nyquista zapisujemy pod rzędem $-N_x/2$. W polu dipolowym uśredniamy
oba znaki tej harmonicznej, aby pole statyczne pozostało rzeczywiste.

Wagi znormalizowanych modów są obserwablami przestrzennymi. Nie określają
sprzężenia anteny, tłumienia ani czułości optycznej. Wagi podprzestrzeni
zdegenerowanej interpretujemy łącznie po ortonormalizacji.

(symbols-and-si-units)=
## Wielkości

| Symbol | Znaczenie | Jednostka |
|---|---|---|
| $E$ | Energia | J |
| $\mathbf m_0,\delta\mathbf m$ | Magnetyzacja względna i jej perturbacja | 1 |
| $\mathbf H, r$ | Pole i norma momentu | A/m |
| $M_s$ | Magnetyzacja nasycenia | A/m |
| $\mu_0$ | Przenikalność próżni | N/A² |
| $V$ | Objętość komórki | m³ |
| $\Lambda,x,y,z,\Delta x$ | Okres, współrzędne i krok | m |
| $N_x,n,i,j,a$ | Liczba komórek i indeksy | 1 |
| $G,q_x,q_y,k_n$ | Wektory sieci odwrotnej, Blocha i widma | rad/m |
| $\mathbf c_n$ | Amplituda przestrzenna | 1 |
| $t$ | Czas | s |
| $\omega$ | Częstość kołowa | rad/s |
| $f$ | Częstotliwość | Hz |
| $\mathsf N$ | Tensor odmagnesowania | 1 |
| $D(k)$ | Symbol laplasjanu | 1/m² |
| $T,P,J,v$ | Bazy, obrót i współrzędne modu | 1 |
| $\gamma_0$ | Współczynnik żyromagnetyczny dla pola H | m/(A s) |
| $W$ | Moment magnetyczny | A m² |
| $K$ | Sztywność w jednostkach pola | A/m |
| $I,w$ | Wagi harmonicznych i detektora | 1 |
| $J_1,J_2$ | Stałe sprzężenia powierzchniowego | J/m² |
| $s$ | Iloczyn skalarny magnetyzacji | 1 |
| $S$ | Pole powierzchni | m² |
| $N_z,u$ | liczba warstw i obwiednia kartezjańska | 1 |

(assumptions-and-validity)=
## Zakres

Obowiązuje linearyzacja w otoczeniu stabilnego stanu, bez RF i tłumienia.
Lokalna orientacja może zmieniać się zarówno w x, jak i w z. Należy sprawdzić
zbieżność względem siatki, przycięcia bazy i rozdzielczości ścian domenowych.
Rozkład harmoniczny nie modeluje losowych defektów poza okresową komórką.

(python-api)=
## Skrypt

Etap study.stages.add_eigenmodes z wyborem method="bdmm", bc="floquet",
operator="full_2x2", damping_policy="ignore" używa standardowej ścieżki
wektorów falowych w rad/m. BlochBasis wybiera największy rząd harmonicznej
oraz opcjonalną liczbę profili grubościowych. Domyślna jest pełna baza.
Źródło provided wymaga stacjonarnej tekstury. Relax minimalizuje energię.
Wariant ograniczony stosuje rzędy od $-M$ do $M$ dla lokalnych amplitud
stycznych oraz pierwsze profile kosinusowe DCT-II w z. Kartezjański wektor
modu po rekonstrukcji może mieć składowe również poza tym zakresem.

```python
"""One period of a saturated film, with a known dipole-exchange dispersion."""

import math

import fullmag as fm

# %% Geometria i stan statyczny
study = fm.study("bdmm_uniform")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
study.interactive(False)

nx, dx, dz = 9, 6e-9, 12e-9
period = nx * dx
size = (period, dx, dz)
study.universe(mode="manual", size=size, center=(0, 0, 0), padding=(0, 0, 0))
study.cell(dx, dx, dz)
study.pbc(x=True, y=True)
film = study.geometry(fm.Box(*size), name="film")
film.Ms = 140.0e3
film.Aex = 3.7e-12
film.m = fm.init.UniformMagnetization((0.0, 0.0, 1.0))
study.b_ext(0.0, 0.0, 0.5)
study.exchange()
study.demag()
study.solver(gamma=2.211e5)
study.save("spectrum")

# %% Pięć modów w każdym punkcie
q = 0.8 * math.pi / period
study.stages.add_eigenmodes(
    stage_id="uniform",
    method="bdmm",
    basis=fm.BlochBasis(harmonics=2, thickness_modes=1),
    operator="full_2x2",
    bc="floquet",
    count=5,
    equilibrium_source="provided",
    k_sampling=fm.KPath(
        [fm.KPoint("-q", (-q, 0, 0)), fm.KPoint("Gamma", (0, 0, 0)), fm.KPoint("+q", (q, 0, 0))],
        [4, 4],
    ),
)
```

W [przykładzie pasków](../../examples/validation/bdmm_stripes.py) inicjalizujemy
jeden obrót magnetyzacji w płaszczyźnie xz przez `fm.init.texture.spiral`.
Można też podać stan z zewnętrznej relaksacji po sprawdzeniu okresu, osi,
kolejności próbek (x, potem z) i siatki.
Ustawienie `provided` sprawdza jego stacjonarność dla energii BDMM.

W Control Room wybierz etap **Eigenmodes** i w polu **Linearized operator**
ustaw **Bloch dynamic matrix (BDMM)**. Puste pola rzędu Fouriera i liczby
profili oznaczają pełną bazę. Wartość zero w pierwszym polu pozostawia
tylko stałą harmoniczną amplitudy stycznej. Dla domen paskowych warto
zacząć od pełnej bazy i zmniejszać ją dopiero po porównaniu częstości,
wag i residuów. Wykres pokazuje domyślnie trzy strefy. Kolory RGB
oznaczają kolejno składowe x, y i z magnetyzacji.

Zarządzane wykonanie wymaga samodzielnego etapu FDM CPU w trybie
`strict` z precyzją `double`. Relaksacja `relax` odbywa się w tej samej
komórce i przy tej samej energii co obliczenie modów. Dla próbek
przekazanych w pamięci przez `SampledMagnetization` dostępne jest
`solve_bdmm`. Do odtworzenia takiej tekstury w scenie wymagany jest plik
źródłowy, który można wskazać przez `fm.init.load_magnetization`.
Ten wariant nie korzysta
z przekazania stanu od wcześniejszego etapu Relax FEM.

| Python | Typ | Domyślnie | SI | Walidacja | Znaczenie | Realizacja | ProblemIR |
|---|---|---|---|---|---|---|---|
| `method` | `str lub None` | `None` | `1` | `bdmm dla konserwatywnych modów` | `Wybór metody` | `FDM CPU FP64` | `study.operator.kind.bdmm` |
| `basis` | `BlochBasis lub None` | `None` | `1` | `tylko z method=bdmm` | `Baza pełna albo obcięta` | `FDM CPU FP64` | `study.operator.kind.bdmm` |
| `BlochBasis.harmonics` | `int lub None` | `None` | `1` | `M ≥ 0, 2M+1 ≤ Nx` | `Najwyższy rząd symetryczny` | `FDM CPU FP64` | `study.operator.kind.bdmm.harmonics` |
| `BlochBasis.thickness_modes` | `int lub None` | `None` | `1` | `1 ≤ P ≤ Nz` | `Liczba profili grubości` | `FDM CPU FP64` | `study.operator.kind.bdmm.thickness_modes` |
| `operator` | `str` | `linearized_llg` | `1` | `wymagane full_2x2` | `Dwie składowe styczne` | `FDM CPU FP64` | `study.operator.kind` |
| `bc` | `str` | `free` | `1` | `wymagane floquet` | `Faza na szwie siatki` | `FDM CPU FP64` | `study.spin_wave_bc` |
| `equilibrium_source` | `str` | `relax` | `1` | `provided lub relax` | `Źródło stanu stacjonarnego` | `FDM CPU FP64` | `study.equilibrium.kind` |
| `k_sampling` | `KPath lub None` | `None` | `rad/m` | `podpisane q w pierwszej strefie, qz=0` | `Próbki wektora Blocha` | `FDM CPU FP64` | `study.k_sampling` |
| `count` | `int` | `10` | `1` | `1 do połowy wymiaru macierzy` | `Limit modów na próbkę` | `FDM CPU FP64` | `study.count` |
| `include_demag` | `bool lub None` | `None` | `1` | `zgodność z energią` | `Pole dipolowe w statyce i dynamice` | `FDM CPU FP64` | `study.operator.include_demag` |

(problem-ir)=
## ProblemIR

StudyIR::Eigenmodes zachowuje geometrię, parametry SI, równowagę i próbki.
EigenOperatorIR::Bdmm przechowuje wybór bazy. Zadany model i faktyczne
wykonanie są osobnymi elementami historii. Dla przykładu powyżej pole
`study.operator` ma postać

```json
{"kind":{"bdmm":{"harmonics":2,"thickness_modes":1}},"include_demag":true}
```

W `SceneDocument` wybór metody jest zapisany jako `eigen_operator="bdmm"`
oraz `bdmm_harmonics` i `bdmm_thickness_modes`. Wartość 0 zachowuje
harmoniczną podstawową, a null zachowuje wszystkie rzędy. Eksport odtwarza
edytowalny etap Pythona.

(round-trip-and-failure-semantics)=
## Błędy i eksport

Nieznana metoda, błędna siatka, nieobsługiwane oddziaływanie, utrata
równowagi, niestabilność lub przekroczenie limitu kończą się diagnostyką.
Wybór użytkownika (requested intent) musi wskazywać FDM CPU double.
Wynik wykonania (resolved execution) wskazuje `fdm_cpu_reference`,
`fdm_bdmm` i faktyczne użycie procesora. Błędy danych (validation errors)
obejmują m.in. składową $q_z$ różną od zera i wyjście poza pierwszą strefę.
Niedozwolone zestawienia (unsupported combinations) obejmują wymuszenie RF,
tłumienie, termikę, mechanikę, wymuszone GPU i FEM. Planer je odrzuca.

(discrete-realization)=
## Realizacje

| Tor | Przeznaczenie |
|---|---|
| FDM CPU | Ograniczony rozmiarem problem referencyjny FP64 |
| FDM GPU | Wymaga oddzielnej realizacji i dowodu rezydencji |
| FEM CPU | Niezależne porównanie przez pełną komórkę Floqueta |
| FEM GPU | Osobny solver Floqueta, poza tą realizacją |

Komórka ma wymiary $N_x\times1\times N_z$. Wymagamy pełnego wypełnienia,
$N_z\le128$, najwyżej 2048 komórek, wymiaru stycznego do 512 oraz do
1025 próbek i 1 048 576 iloczynów komórka × mod × próbka. Nakładające
się warstwy, niemagnetyczne przerwy i różne skalarne DMI między
obiektami nie należą do obsługiwanego przypadku. Wymiana w objętości
korzysta ze średniej harmonicznej, a granica obiektów bez IEC rozłącza
ich wymianę. Sprzężenie dipolowe pozostaje aktywne przy włączonym demag.

Relaksacja stosuje krok Barzilaia–Borweina z kontrolą spadku energii Armijo.
Stan dostarczony przez użytkownika musi spełniać $r\le10^{-3}$ A/m.
Relaksacja własna ma limit 20 000 iteracji i cel
$r\le\min(10^{-3},\max(10^{-6},64\epsilon H_s))$ w A/m.
$H_s$ to skala pola z wymiany, anizotropii, DMI, pola zewnętrznego,
magnetyzacji i sprzężeń warstw, a $\epsilon$ to precyzja maszynowa FP64.
Dokładność relaksacji ma znaczenie zwłaszcza w pobliżu modu translacji.
Pozostały moment siły może tam zmienić znak najmniejszej krzywizny.
Dla $K_P=P^\dagger K P=LL^\dagger$ diagonalizujemy
$-i\gamma_0 L^\dagger J L$. Dla wymiaru $d$ stosujemy próg
$\tau=256\epsilon d\max_{ij}|(K_P)_{ij}|$. Rozkład Choleskiego
macierzy $K_P-\tau I$ sprawdza, czy cała sztywność leży powyżej progu.
Właściwe częstości liczymy zawsze z macierzy bez przesunięcia.
Jeśli test zawodzi, rozkład spektralny rozróżnia jądro numeryczne
($|\lambda|\le\tau$) i niestabilność ($\lambda<-\tau$).
W zredukowanej bazie badana stabilność dotyczy tej podprzestrzeni.

Dla obu rozkładów hermitowskich przypisujemy wartość własną do
konkretnej kolumny $y$ przez iloraz Rayleigha
$\operatorname{Re}(y^\dagger A y)/(y^\dagger y)$, gdzie $A$ oznacza
sztywność albo operator częstości. Robimy to przed wyborem liczby modów.
Przy bliskich częstościach samo porównanie uporządkowanych wartości
nie wykrywa zamiany profili. Dlatego sprawdzamy też residuum każdej
pary w oryginalnym równaniu ruchu.

(implementation-mapping)=
## Własność

Tensor warstwowy pozostaje w fullmag-fdm-demag. Planer sprawdza
dopuszczalność, warstwa wykonawcza publikuje częstotliwości, profile,
wagi i diagnostykę w artefaktach etapu.

W `eigen/spectrum.v2.json` tablica `samples` zawiera całą ścieżkę.
Pole `modes` w korzeniu jest widokiem pierwszej próbki. `raw_mode_index`
identyfikuje mod przed filtrowaniem, a `band_index` wynika ze śledzenia
nakładania obwiedni między sąsiadami. Przy przecięciach trzeba kontrolować
`tracking_confidence` i `tracking_edge`. Obwiednie są w
`eigen/bdmm/envelopes.c128`, little endian, kształt $[N_z,N_x,3]$,
pozycja `envelope_offset_bytes`. Do odczytu służą `load_bdmm_spectrum`,
`load_mode_envelope` i `project_mode_envelope` w `fullmag.analysis.bdmm`.

Do skanu można użyć `solve_bdmm(problem, k_range_rad_per_m=(-8e7, 8e7))`
z modułu `fullmag.analysis.bdmm`. Natywne rozszerzenie wykonuje plan w pamięci.
Zwraca stan i wagi w zadanym przedziale, bez archiwum obwiedni.
W `fullmag.analysis.bdmm_fit` funkcja `evaluate_candidates` zachowuje błędy
poszczególnych prób. `fit_parameters` dopasowuje parametry w granicach.
Koszt wykorzystuje częstości i ich niepewności, z przypisaniem obserwacji
do różnych modów. Tę samą linię powtórzoną w różnych strefach należy
potraktować jako jedną obserwację. `optimize_period` wymaga energii na
jednostkę powierzchni po ponownej relaksacji. Zmiana okresu zmienia również
wektor sieci odwrotnej i odwzorowanie $k$ na $q$.

Po zapisie wyniku przez API wskaż w `load_bdmm_spectrum` katalog etapu
z plikiem `frequency_domain/generation.v2.json`. Czytnik sprawdza sumy
kontrolne widma i obwiedni. Dla starszego układu plików można przekazać
bezpośrednio `eigen/spectrum.v2.json`. [Skrypt wykresu](../../examples/validation/plot_bdmm.py)
przyjmuje ten sam argument i zapisuje obraz wskazany przez `--out`.
Opcja `--mumax` dodaje porównanie z trajektorią Zarr. Wymaga porównywalnego
stanu równowagi, tej samej osi propagacji i wyboru projekcji po grubości.
Nie należy utożsamiać intensywności po wzbudzeniu z wagami modów.

(validation)=
## Walidacja

Sprawdzić granicę jednorodnego filmu, znak fazy fali, antyfazową
dwuwarstwę, pochodną energii, stacjonarność, symetrię ważoną, Parsevala,
jądro i ujemną sztywność. Porównać pełną i zredukowaną bazę oraz śledzić
zbieżność przy zagęszczaniu siatki. Odtworzenie wykresów eksperymentalnych
wymaga odrębnych danych materiałowych i definicji detektora.

[Kontrola filmu](../../examples/validation/check_bdmm_uniform.py) porównuje
45 częstości z analitycznym wynikiem dipolowo-wymiennym na tej samej siatce
i przelicza wagi z obwiedni. Dopuszczalny względny błąd częstości wynosi
$10^{-8}$, bezwzględny błąd wagi $10^{-10}$. Residuum w rzucie
`projected_residual_relative_l2` powyżej $10^{-7}$ zatrzymuje obliczenia.
Residuum w całej przestrzeni `residual_relative_l2` mierzy także błąd
obcięcia bazy. Oba odnoszą normę błędu do większej z wartości
$\gamma_0\max |(K_P)_{ij}|$ i $|\omega|$. Nawet niski błąd w rzucie
wymaga kontroli zbieżności częstości i wag pod wpływem zwiększania bazy.

[Kontrola pasków](../../examples/validation/check_bdmm_stripes.py) korzysta
z tego samego stanu równowagi. Dla tej jednowarstwowej cykloidy
przy $q_y=0$ sztywności wychylenia w płaszczyźnie xz i wychylenia
wzdłuż y tworzą osobne bloki. Po wyeliminowaniu jednej współrzędnej
kwadraty częstości wynikają z wartości własnych iloczynu tych bloków.
Skrypt buduje je w NumPy przez jawną macierz fal płaskich. Porównuje
328 częstości, sprawdza zespolone obwiednie w obu równaniach ruchu
i przelicza 13 448 wektorów wag. Granice błędu wynoszą $10^{-8}$ dla
częstości względnej i normy residuum podzielonej przez $|\omega|$
oraz $10^{-10}$ dla składowej normalnej i wag. To test dyskretnego
modelu dla ustalonego okresu. Porównanie z dynamiką czasową wymaga
osobnego przebiegu.

Przed dopasowaniem powtórz relaksację i obliczenie dyspersji dla kilku
wartości `nx`, zachowując okres, grubość i parametry materiałowe.
Przykład z 41 komórkami służy do sprawdzania równań na ustalonej siatce.
W tym przykładzie siatka przypina położenie ścian i daje pozorną przerwę
około 0,68 GHz w punkcie $q=0$. Przy zagęszczaniu siatki najniższy mod
zbliża się do zera. Przed wykorzystaniem przerwy w dopasowaniu trzeba
sprawdzić jej zbieżność w jednostkach częstotliwości. Błąd względny
względem zera jest nieokreślony.

(limitations)=
## Granice weryfikacji

Sama nota i testy operatora nie kwalifikują czasu skanu ani GPU.

(scientific-bibliography)=
## Literatura

- [Henry, Gladii i Bailleul, tensory fal płaskich](https://arxiv.org/abs/1611.06153)
- [Gonzalez-Chavez i in., dyskretyzacja macierzy dynamicznej](https://arxiv.org/abs/2401.02933)
- [Buijnsters i in., mody zerowe](https://doi.org/10.1103/PhysRevB.89.174433)
- [Grassi i in., przesunięcie pasków](https://doi.org/10.1103/PhysRevB.105.094444)

(source-code-index)=
## Indeks źródeł

| Plik | Symbol | Odpowiedzialność |
|---|---|---|
| `packages/fullmag-py/src/fullmag/model/eigen.py` | `class BlochBasis` | Granice bazy |
| `packages/fullmag-py/src/fullmag/world.py` | `add_eigenmodes` | Budowa etapu |
| `crates/fullmag-ir/src/study.rs` | `BlochBasisIR` | Zapis bazy |
| `crates/fullmag-ir/src/plan.rs` | `validate_bdmm` | Weryfikacja planu przed obliczeniami |
| `crates/fullmag-plan/src/bdmm.rs` | `plan_fdm_bdmm` | Siatka, materiały i pary powierzchni |
| `crates/fullmag-fdm-demag/src/bloch_slab.rs` | `BlochSlabOperator` | Tensor Greena warstw |
| `crates/fullmag-runner/src/fdm/bdmm/mod.rs` | `static_field_and_energy` | Energia i moment w równowadze |
| `crates/fullmag-runner/src/fdm/bdmm/field.rs` | `apply` | Pole i jego pochodna |
| `crates/fullmag-runner/src/fdm/bdmm/spectrum.rs` | `Basis` | Baza Fouriera i profile DCT |
| `crates/fullmag-runner/src/fdm/bdmm/spectrum.rs` | `solve` | Redukcja hermitowska i jądro |
| `crates/fullmag-runner/src/fdm/bdmm/spectrum.rs` | `make_mode` | Obwiednia i residua |
| `crates/fullmag-runner/src/eigen/tracking.rs` | `track_branches` | Ciągłość gałęzi |
| `crates/fullmag-runner/src/fdm/bdmm_run.rs` | `harmonics` | Wagi i rozwinięcie stref |
| `crates/fullmag-runner/src/fdm/bdmm_run.rs` | `solve_bdmm_spectrum_json` | Wykonanie próby w pamięci |
| `crates/fullmag-api/src/accepted_bdmm_worker.rs` | `prepare_bdmm` | Powiązanie planu BDMM z wykonaniem i publikacją etapu |
| `packages/fullmag-py/src/fullmag/analysis/bdmm.py` | `_committed_root` | Odczyt zapisanego widma i weryfikacja obwiedni |
| `packages/fullmag-py/src/fullmag/analysis/bdmm.py` | `solve_bdmm` | Wywołanie z Pythona |
| `packages/fullmag-py/src/fullmag/analysis/bdmm.py` | `project_mode_envelope` | Wybrana głębokość detekcji |
| `packages/fullmag-py/src/fullmag/analysis/bdmm_fit.py` | `fit_frequencies` | Przypisanie obserwacji i koszt |
| `examples/validation/check_bdmm_uniform.py` | `check_uniform` | Niezależna kontrola modów jednorodnego filmu |
| `examples/validation/check_bdmm_stripes.py` | `check_stripes` | Kontrola częstości, obwiedni i wag jednowarstwowej cykloidy |
