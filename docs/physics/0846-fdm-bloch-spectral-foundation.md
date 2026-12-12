# Warstwowy operator spektralny Blocha FDM CPU

(problem-statement)=
## Problem fizyczny

Ta nota definiuje źródłowy operator dla komórki `1 × 1 × Nz`: warstwy są jednorodne w płaszczyźnie, wektor falowy $\mathbf k_\parallel=(k_x,k_y)$ jest ciągły i ze znakiem, a kierunek $z$ pozostaje otwarty. Dostarczona magnetyzacja jest zespoloną amplitudą obwiedni, a pole fizyczne ma fazę $\exp(-\mathrm i\mathbf k_\parallel\cdot\mathbf r_\parallel)$.

Operator demagnetyzacji używa dokładnych średnich warstwowych z równania magnetostatycznego w nieograniczonej przestrzeni. Operator wymiany używa natomiast zadanego stencil'u FDM na siatce o jednej komórce w każdej osi Blocha. Są to dwa różne modele dyskretyzacji. Ciągły model referencyjny filmu opisuje [0842](0842-conservative-nonlinear-spin-wave-eigenmodes.md); niniejsza nota nie zmienia jego wyników ani kontraktu.

(governing-equations)=
## Równania

Przyjmujemy $k=\sqrt{k_x^2+k_y^2}$ oraz fazor przestrzenny $\exp(-\mathrm i\mathbf k_\parallel\cdot\mathbf r_\parallel)$. Jądro operatora pola jest sumą tensorów geometrycznych z czynnikiem Blocha $\exp(+\mathrm i\mathbf k_\parallel\cdot\mathbf R_\parallel)$ dla $\mathbf R=\mathbf r_{\rm dst}-\mathbf r_{\rm src}$.

```{math}
:label: fdm-bloch-wavevector
k=\sqrt{k_x^2+k_y^2},\qquad \widehat k_x=\frac{k_x}{k},\qquad \widehat k_y=\frac{k_y}{k}.
```

Dla warstwy własnej o grubości $h$ funkcja $P_{00}$ ma stabilną postać z granicą w zerze:

```{math}
:label: fdm-bloch-p00
P_{00}(\xi)=1+\frac{\operatorname{expm1}(-\xi)}{\xi},\qquad P_{00}(0)=0.
```

```{math}
:label: fdm-bloch-self
\widetilde{\mathsf N}_{s\leftarrow s}(\mathbf k_\parallel)=
\begin{bmatrix}
P_{00}(kh)\widehat k_x^2 & P_{00}(kh)\widehat k_x\widehat k_y & 0\\
P_{00}(kh)\widehat k_x\widehat k_y & P_{00}(kh)\widehat k_y^2 & 0\\
0&0&1-P_{00}(kh)
\end{bmatrix}\quad(k>0).
```

Dla rozłącznych lub stykających się warstw źródłowej i docelowej definiujemy $\delta_z=z_d-z_s$, $g=\max(0,|\delta_z|-(h_s+h_d)/2)$ oraz

```{math}
:label: fdm-bloch-transfer-factor
f_{d\leftarrow s}(k)=
\frac{1-\mathrm e^{-kh_s}}{2kh_d}
\left(1-\mathrm e^{-kh_d}\right)\mathrm e^{-kg}.
```

```{math}
:label: fdm-bloch-transfer
\widetilde{\mathsf N}_{d\leftarrow s}(\mathbf k_\parallel)=f_{d\leftarrow s}(k)
\begin{bmatrix}
\widehat k_x^2&\widehat k_x\widehat k_y&-\mathrm i\,\operatorname{sgn}(\delta_z)\widehat k_x\\
\widehat k_x\widehat k_y&\widehat k_y^2&-\mathrm i\,\operatorname{sgn}(\delta_z)\widehat k_y\\
-\mathrm i\,\operatorname{sgn}(\delta_z)\widehat k_x&-\mathrm i\,\operatorname{sgn}(\delta_z)\widehat k_y&-1
\end{bmatrix}\quad(k>0).
```

Przy prawdziwym punkcie $\Gamma$, czyli $k=0$, wszystkie składowe są dokładnie zerowe poza normalną składową własną:

```{math}
:label: fdm-bloch-gamma
\widetilde N_{zz,d\leftarrow s}(\mathbf 0)=
\frac{\max\!\left(0,\min(z_d+h_d/2,z_s+h_s/2)-\max(z_d-h_d/2,z_s-h_s/2)\right)}{h_d}.
```

Dla niepokrywających się stosów jest to $1$ dla warstwy własnej oraz $0$ dla różnych warstw. Znak pola stosuje konwencję Fullmaga:

```{math}
:label: fdm-bloch-demag-field
\mathbf H_{d,\mathbf k}=-\widetilde{\mathsf N}(\mathbf k)\mathbf M_{\mathbf k}.
```

Wymiana in-plane używa faz sąsiednich komórek $\zeta_\alpha^{(\pm)}=\exp(\mp\mathrm i k_\alpha\Delta x_\alpha)$. Dla jednej komórki w osi periodycznej oba sąsiedztwa wracają do tej samej amplitudy; ich suma daje okresowy symbol różnicowy:

```{math}
:label: fdm-bloch-exchange-symbol
D_\alpha(k_\alpha)=\frac{\zeta_\alpha^{(+)}+\zeta_\alpha^{(-)}-2}{\Delta x_\alpha^2}
=-\frac{4\sin^2(k_\alpha\Delta x_\alpha/2)}{\Delta x_\alpha^2},\qquad \alpha\in\{x,y\}.
```

Na stykającej się ścianie w kierunku otwartym $z$ strumień wymiany łączy dwie aktywne warstwy. Dla $d_{ij}=(h_i+h_j)/2$ ciągłość strumienia daje $A_{f,ij}=(h_i+h_j)/(h_i/A_i+h_j/A_j)$, czyli średnią harmoniczną ważoną grubościami. Wynika ona z dodania oporów wymiany obu półkomórek, $h_i/(2A_i)$ i $h_j/(2A_j)$. Przy $A_i=0$ lub $A_j=0$ strumień zanika. Wkład do pola warstwy $i$ wynosi

```{math}
:label: fdm-bloch-exchange-z
\mathbf H_{{\rm ex},i}^{(z)}=\frac{2A_{f,ij}}{\mu_0 M_{s,i}h_i d_{ij}}(\mathbf u_j-\mathbf u_i).
```

Suma in-plane i wszystkich istniejących ścian z jest polem wymiany. Brakująca ściana, warstwa nieaktywna albo dodatnia szczelina nie dodaje członu do strumienia. Przy braku sąsiada odpowiada to warunkowi Neumanna. Dla jednorodnej warstwy $D_\alpha(k)=-k_\alpha^2+O(k_\alpha^4\Delta x_\alpha^2)$, natomiast dokładny symbol FDM jest okresowy w $k_\alpha$ z okresem $2\pi/\Delta x_\alpha$.

(symbols-and-si-units)=
## Symbole i jednostki SI

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $k$ | Norma in-plane wektora falowego | $\mathrm{rad\,m^{-1}}$ |
| $k_x$ | Składowa wektora falowego w osi x | $\mathrm{rad\,m^{-1}}$ |
| $k_y$ | Składowa wektora falowego w osi y | $\mathrm{rad\,m^{-1}}$ |
| $\widehat k_x$ | Kierunkowa składowa wektora falowego | $1$ |
| $\widehat k_y$ | Kierunkowa składowa wektora falowego | $1$ |
| $\mathbf k_\parallel$ | Ciągły wektor Blocha w płaszczyźnie warstw | $\mathrm{rad\,m^{-1}}$ |
| $\mathbf r_\parallel$ | Położenie w płaszczyźnie warstw | $\mathrm m$ |
| $\mathbf R$ | Wektor od źródła do celu | $\mathrm m$ |
| $z_s$ | Środek warstwy źródłowej | $\mathrm m$ |
| $z_d$ | Środek warstwy docelowej | $\mathrm m$ |
| $h$ | Grubość warstwy własnej | $\mathrm m$ |
| $h_s$ | Grubość warstwy źródłowej | $\mathrm m$ |
| $h_d$ | Grubość warstwy docelowej | $\mathrm m$ |
| $\widetilde N_{zz,d\leftarrow s}$ | Normalna składowa tensora transferowego | $1$ |
| $k_\alpha$ | Składowa wektora falowego w osi $\alpha$ | $\mathrm{rad\,m^{-1}}$ |
| $h_i$ | Grubość warstwy $i$ | $\mathrm m$ |
| $\mathbf u_j$ | Zespolona amplituda magnetyzacji warstwy $j$ | $\mathrm{A\,m^{-1}}$ |
| $\delta_z$ | Różnica położeń środków $z_d-z_s$ | $\mathrm m$ |
| $g$ | Odstęp próżni między warstwami | $\mathrm m$ |
| $\xi$ | Bezwymiarowy argument $kh$ funkcji $P_{00}$ | $1$ |
| $P_{00}$ | Czynnik średniego własnego tensora cienkiej warstwy | $1$ |
| $f_{d\leftarrow s}$ | Czynnik transferu demagnetyzacji | $1$ |
| $\mathsf N$ | Bezwymiarowy tensor demagnetyzacji | $1$ |
| $\mathbf M_{\mathbf k}$ | Zespolona amplituda magnetyzacji źródłowej | $\mathrm{A\,m^{-1}}$ |
| $\mathbf H_{d,\mathbf k}$ | Zespolona amplituda pola demagnetyzującego | $\mathrm{A\,m^{-1}}$ |
| $\zeta_\alpha^{(\pm)}$ | Faza sąsiada Blocha w osi $\alpha$ | $1$ |
| $\Delta x_\alpha$ | Rozmiar komórki w osi in-plane $\alpha$ | $\mathrm m$ |
| $D_\alpha$ | Symbol Laplasjanu różnicowego w osi $\alpha$ | $\mathrm{m^{-2}}$ |
| $\mathbf u_i$ | Zespolona amplituda magnetyzacji warstwy $i$ | $\mathrm{A\,m^{-1}}$ |
| $A_i$ | Sztywność wymiany warstwy $i$ | $\mathrm{J\,m^{-1}}$ |
| $A_{f,ij}$ | Harmonicznie uśredniona sztywność ściany $i,j$ | $\mathrm{J\,m^{-1}}$ |
| $d_{ij}$ | Odległość środków warstw sąsiadujących | $\mathrm m$ |
| $M_{s,i}$ | Magnetyzacja nasycenia warstwy $i$ | $\mathrm{A\,m^{-1}}$ |
| $\mu_0$ | Przenikalność magnetyczna próżni | $\mathrm{N\,A^{-2}}$ |
| $\mathbf H_{{\rm ex},i}^{(z)}$ | Wkład pola wymiany przez ścianę z | $\mathrm{A\,m^{-1}}$ |
| $i,j,s,d,\alpha$ | Indeksy warstw, osi i stron pary | $1$ |
| $\operatorname{sgn}(\delta_z)$ | Orientacja pary warstw | $1$ |
| $\operatorname{expm1}$ | Stabilna funkcja $\exp(x)-1$ | $1$ |

(assumptions-and-validity)=
## Założenia i zakres ważności

1. Demagnetyzacja zakłada translacyjną niezmienniczość w x/y i nieskończoną otwartą przestrzeń. Amplituda jest stała w obrębie każdej warstwy z. Wzory $P_{00}$ i transferu są dokładnymi średnimi Green'a Blocha dla tego modelu; nie są skończonym splotem Newella po lateralnych komórkach.
2. Przedziały warstw w z nie mogą się nakładać. Dopuszczone są warstwy stykające się, warstwy z pustą szczeliną oraz dowolne dodatnie, różne grubości.
3. Wymiana jest dyskretną różnicą skończoną na jednej komórce x/y i warstwach z. To odrębna realizacja od ciągłego in-plane modelu w 0842. Granica symbolu wymiany jest zgodna dla $|k_\alpha\Delta x_\alpha|\to0$; przy skończonym kroku zachowana jest okresowość Brillouina.
4. Pole jest liniowym operatorem skalarnego magnetostatycznego tensora na zespolonych amplitudach. Nie zawiera rzutowania stycznego, bazy równowagi, anizotropii, DMI, tłumienia ani równania LLG.

(python-api)=
## Interfejs i przykład referencyjny

Symbole poniżej opisują reużywalne operatory Rust. Skrypt [fdm_bloch_slab_eigen.py](../../examples/validation/fdm_bloch_slab_eigen.py) pokazuje ich użycie przez kanoniczny etap widma.

| Rust API | Typy argumentów | Domyślne wartości | Jednostki SI | Walidacja | Znaczenie | Tor | ProblemIR |
|---|---|---|---|---|---|---|---|
| `BlochLayer::new(center_z_m, thickness_z_m)` | `f64`, `f64` | wymagane | $\mathrm m$ | wartości sprawdza `try_new`; środek skończony, grubość dodatnia | geometria warstwy | FDM CPU, FP64 | brak mapowania |
| `BlochExchangeLayer::new(geometry, Ms, Aex, active)` | `BlochLayer`, `f64`, `f64`, `bool` | wymagane | $\mathrm{A\,m^{-1}}$, $\mathrm{J\,m^{-1}}$, $1$ | `try_new` wymaga dla aktywnej warstwy $M_s>0$, $A_{ex}\ge0$ | geometria, materiał i maska wymiany | FDM CPU, FP64 | brak mapowania |
| `BlochSlabOperator::try_new(layers, kx, ky)` | `&[BlochLayer]`, `f64`, `f64` | wymagane | metry; $\mathrm{rad\,m^{-1}}$ | warstwy niepuste, środki skończone, grubości dodatnie, przedziały rozłączne, k skończony | buduje dokładne własne i transferowe tensory | FDM CPU, FP64 | brak mapowania |
| `BlochSlabOperator::tensor(dst, src)` | `usize`, `usize` | wymagane | $1$ | indeks poza zakresem zwraca `None` | odczyt zespolonego bloku $3\times3$ | FDM CPU, FP64 | brak mapowania |
| `BlochSlabOperator::apply_demag_field(M)` | `&[[Complex<f64>; 3]]` | wymagane | $\mathrm{A\,m^{-1}}$ | liczba wektorów równa liczbie warstw | stosuje $-\mathsf N(k)M$ | FDM CPU, FP64 | brak mapowania |
| `BlochTensor.components` | `[[Complex<f64>; 3]; 3]` | wyjście | $1$ | niemutowalny blok operatora | tensor w kolejności pole × magnetyzacja | FDM CPU, FP64 | brak mapowania |
| `BlochExchangeOperator::try_new(layers, kx, ky, dx, dy)` | `&[BlochExchangeLayer]`, `f64`, `f64`, `f64`, `f64` | wymagane | $\mathrm m$; $\mathrm{rad\,m^{-1}}$ | geometria rozłączna, $M_s>0$, $A_{ex}\ge0$, $\Delta x,\Delta y>0$ | buduje dyskretny symbol in-plane i ściany z | FDM CPU, FP64 | brak mapowania |
| `BlochExchangeOperator::apply_exchange_field(M)` | `&[[Complex<f64>; 3]]` | wymagane | $\mathrm{A\,m^{-1}}$ | liczba wektorów równa liczbie warstw | stosuje dyskretną wymianę | FDM CPU, FP64 | brak mapowania |
| `BlochExchangeOperator::lateral_laplacian_symbol_per_m2()` | brak | — | $\mathrm{m^{-2}}$ | wartość skończona po konstrukcji | odczyt symbolu sumy osi x/y | FDM CPU, FP64 | brak mapowania |

Pozostałe gettery udostępniają liczbę warstw, wejściowy wektor falowy, geometrię warstw i kroki $\Delta x,\Delta y$ bez zmiany modelu. Etap widma korzysta z obu operatorów.

Poniższy blok jest niezależnym, kopiowalnym oracle'em wzorów skalarnych. Nie uruchamia silnika ani solvera.

```python
# %% Referencyjne czynniki własny i transferowy dla dwóch warstw.
import math

def p00(x):
    if x == 0.0:
        return 0.0
    if x < 0.1:
        return x * (0.5 + x * (-1.0 / 6.0 + x * (1.0 / 24.0 - x / 120.0)))
    return 1.0 + math.expm1(-x) / x

def transfer(k, h_source, h_destination, gap):
    if k == 0.0:
        return 0.0
    source = -math.expm1(-k * h_source)
    destination = -math.expm1(-k * h_destination)
    return source * destination / (2.0 * k * h_destination) * math.exp(-k * gap)

k = 2.0e7
h = 5.0e-9
assert math.isclose(p00(k * h), 1.0 + math.expm1(-k * h) / (k * h), rel_tol=1.0e-14)
f = transfer(k, 4.0e-9, 6.0e-9, 3.0e-9)
assert 0.0 < f < 0.5
assert transfer(0.0, 4.0e-9, 6.0e-9, 3.0e-9) == 0.0
```

### Wejście do widma warstwowego

Etap `study.stages.add_eigenmodes` z `bc="floquet"` wiąże operator
warstwowy ze znakiem wektora falowego z `k_vector` lub `k_sampling`.
Zakres obejmuje pojedynczą siatkę $1\times1\times N_z$, periodyczne
osie $x,y$, otwartą oś $z$, jawne `device="cpu"`, FP64 i
`equilibrium_source="provided"` z `operator="full_2x2"`. Etap oblicza widmo zachowawcze
dla oddzielnych sektorów w pierwszej strefie Brillouina.
W każdej próbce materializujemy operator w odpowiadającym jej
podpisanym sektorze. Warunki równowagi i residuum są weryfikowane
przez solver. Wynik kernela zawiera też wektor modu. Adapter publikuje częstotliwości
i certyfikaty. Przekazanie modu do Kerr–Bloch wymaga osobnego adaptera.

(problem-ir)=
## ProblemIR i provenance

`StudyIR::Eigenmodes` z `bc="floquet"` zachowuje
`k_sampling`, `operator.include_demag` i źródło równowagi.
Na ścieżce FDM CPU pole `FdmEigenPlanIR.elastodynamics` przyjmuje
`None`. Requested intent określa autora ustawienie urządzenia CPU.
Resolved execution używa istniejącej tożsamości silnika
`fdm_cpu_reference` i publikuje hermitowski algorytm warstwowy FP64
jako `solver_model="fdm_bloch_slab_hermitian"`.
Operator demagnetyzacji jest rozpoznawalny w provenance.
Próbki z osobnych $\mathbf k$ mają lokalnie uporządkowane częstości.
Identyfikacja gałęzi wzdłuż drogi wymaga śledzenia modów.

(round-trip-and-failure-semantics)=

Validation errors obejmują zły rozmiar siatki, niefinitywne $\mathbf k$,
nieaktywną warstwę lub równowagę poza tolerancją momentu. Unsupported combinations obejmują GPU, DMI, niezrealizowane dodatkowe interakcje
i siatki inne niż $1\times1\times N_z$. W granicach wersji referencyjnej
publikujemy widmo JSON oraz CSV, w tym podpisane $\mathbf k$
i residua poszczególnych modów.

(discrete-realization)=
## Realizacja dyskretna

`BlochSlabOperator` przechowuje wszystkie $L^2$ bloków FP64, gdzie $L$ jest liczbą warstw. Każdy blok ma dziewięć zespolonych wpisów. Złożoność pamięci i mnożenia wynosi $O(L^2)$; moduł jest dokładnym małym operatorem referencyjnym, nie FFT ani produkcyjnym solwerem dużego przekroju. Odwrócenie wektora falowego sprzęga każdy wpis: $\widetilde{\mathsf N}(-\mathbf k)=\widetilde{\mathsf N}(+\mathbf k)^*$. Wagi objętościowe na warstwę są proporcjonalne do $h_i$, dlatego pary transferowe spełniają $h_d\widetilde{\mathsf N}_{d\leftarrow s}=h_s\widetilde{\mathsf N}_{s\leftarrow d}^{H}$.

`BlochExchangeOperator` przechowuje współczynniki istniejących ścian i stosuje stencil bez alokacji wewnątrz ścian; samo wywołanie zwraca nowy wektor pola. W osi periodycznej o jednej komórce fazy $e^{\mp ik\Delta}$ działają na tę samą amplitudę, stąd symbol sinusowy, który nie traci małych $k\Delta$ przez odejmowanie $2\cos(k\Delta)-2$. Na brakujących ścianach z pomijane są obie wartości brzegowe, co jest równoważne ghost value równej wartości komórki i zapewnia zerowy strumień. Odległość środków na wspólnej ścianie to suma grubości półkomórek. Dla regularnej siatki wykonawca tworzy połączenia według kolejnych indeksów z. Współrzędne przelicza względem początku stosu, ponieważ operator zależy od różnic położeń. Dla ogólnego stosu wykrywa styk z tolerancją uwzględniającą precyzję podanych współrzędnych. Przy różnym $M_s$ operator pola jest hermitowski w iloczynie ważonym $M_{s,i}h_i$.

(implementation-mapping)=
## Mapa realizacji

| Twierdzenie | Kod | Symbol | Odpowiedzialność | Status |
|---|---|---|---|---|
| Własny i transferowy tensor Blocha | `crates/fullmag-fdm-demag/src/bloch_slab.rs` | `slab_pair_tensor` | budowa bloków z ciągłym $k$ i podpisaną fazą | źródło dodane; compile/runtime nieuruchomione |
| Stabilny czynnik własny | `crates/fullmag-fdm-demag/src/bloch_slab.rs` | `thin_film_p00` | szereg wokół zera oraz `expm1` | źródło dodane; compile/runtime nieuruchomione |
| Demag dla złożonego wektora | `crates/fullmag-fdm-demag/src/bloch_slab.rs` | `BlochSlabOperator` | $-\mathsf N M$ w FP64 | biblioteczna droga wykonawcza; bez rejestracji solvera |
| Fazowana wymiana warstwowa | `crates/fullmag-fdm-demag/src/bloch_slab.rs` | `BlochExchangeOperator` | periodyczny stencil x/y i ściany z | źródło dodane; compile/runtime nieuruchomione |
| Wybór solvera widmowego FDM | `crates/fullmag-plan/src/lib.rs` | `plan` | kieruje zachowawczy etap Blocha do walidacji geometrii warstwowej | źródło |
| Warunki etapu warstwowego | `crates/fullmag-plan/src/fdm.rs` | `plan_fdm_bloch_slab_eigen` | ogranicza parametry siatki, fizykę, urządzenie i sektory | źródło |
| Obliczenie i publikacja widma | `crates/fullmag-runner/src/fdm/spectral.rs` | `execute_fdm_eigen` | wywołuje hermitowski solver warstwowy i zapisuje wyniki | źródło |

[Nota o solverze warstwowym](0852-fdm-linear-bloch-slab-eigensolver.md) opisuje styczny ołówek LLG, przekształcenie hermitowskie i residua. Sesja, możliwości i artefakty wskazują ten sam silnik fdm_cpu_reference. Żądanie realizacji fdm_cpu_native_hpc jest odrzucane na ścieżce rozstrzygnięcia i wykonania. Bramka CI uruchamia skrypt z trzema sektorami w pełnej sesji CLI i sprawdza jego receipt oraz widma.

(validation)=
## Walidacja

Dodane testy `crates/fullmag-fdm-demag/tests/bloch_slab.rs` sprawdzają: zamknięty wzór własnego czynnika; zastosowanie znaku $-\mathsf N\mathbf M$ do zespolonego wektora; zamknięty wzór podpisanego transferu; dokładny punkt $\Gamma$; sprzężenie $\pm\mathbf k$; hermitowskość transferu ważoną grubością; granice $kh\ll1$ i $kh\gg1$; okresowość symbolu wymiany; granicę $k\Delta\to0$; hermitowskość wymiany ważoną objętością magnetyczną; oraz brak strumienia na brakujących ścianach.

Kod Rust przeszedł parser `rustfmt --edition 2021` przed skopiowaniem do worktree. Nie uruchomiono kompilacji ani testów Cargo na hoście; dlatego testy Rust mają status dodane, niewykonane. Niezależny blok Pythona w tej nocie należy sprawdzić uruchomieniem interpretera. Brak wyniku zarządzanego runtime oznacza, że tor CPU w solverze oraz porównanie FEM/FDM pozostają niezweryfikowane.

Przypadek testowy [fdm_bloch_slab_eigen.py](../../examples/validation/fdm_bloch_slab_eigen.py)
autoruje trzy sektory $\Gamma$ oraz $\pm k$ do kanonicznego IR.
[Checker Kittela](../../examples/validation/check_fdm_bloch_slab_eigen.py)
porównuje zapisane własne częstości z jednowarstwową dyspersją
uwzględniającą dyskretną wymianę i poprzeczny czynnik demagnetyzacji.
Uruchomienie skryptu potwierdziło autorowanie. Porównanie widm
wymaga wykonania tego etapu. Test integracyjny Rust sprawdza
niezależnie ścieżkę od planu do widma JSON dla drogi $-k,0,+k$.
Bramkę uruchamia zadanie CI `bootstrap-rust`.

(limitations)=
## Ograniczenia

Etap obejmuje warstwową geometrię `1 × 1 × Nz` i wektor
falowy w płaszczyźnie. Model przyjmuje otwarte brzegi w osi $z$,
jednorodne pole przyłożone, wymianę i opcjonalną demagnetyzację.
GPU, DMI, anizotropia, tłumienie, skończony przekrój lateralny,
geometria z maskami, zapis wektorów modów i śledzenie gałęzi
pozostają poza tym zakresem.

(scientific-bibliography)=
## Źródła naukowe

1. A. J. Newell, W. Williams, and D. J. Dunlop, “A generalization of the demagnetizing tensor for nonuniform magnetization,” *Journal of Geophysical Research: Solid Earth* 98, 9551–9555 (1993), [doi:10.1029/93JE01171](https://doi.org/10.1029/93JE01171).
2. S. Lepadatu, “Efficient computation of demagnetizing fields for magnetic multilayers using multilayered convolution,” *Journal of Applied Physics* 126, 103903 (2019), [doi:10.1063/1.5116754](https://doi.org/10.1063/1.5116754).
3. `docs/physics/0842-conservative-nonlinear-spin-wave-eigenmodes.md`, sekcja „Film i wielowarstwa 1D wzdłuż grubości”: ciągła płaszczyzna odniesienia oddzielona od dyskretnego symbolu wymiany FDM tej noty.

(source-code-index)=
## Indeks źródeł kodu

Baza operatorów warstwowych jest przypięta do commita `f509cb572ece086ecae29c884a8df32b728ba984`. Testy integracji etapu oczekują wykonania w CI.

| Równanie / twierdzenie | Ścieżka | Symbol | Odpowiedzialność | Tor | Test | Status dowodu | Link immutable |
|---|---|---|---|---|---|---|---|
| Własny i transferowy tensor Blocha | `crates/fullmag-fdm-demag/src/bloch_slab.rs` | `slab_pair_tensor` | dokładna warstwowa średnia magnetostatyczna | FDM CPU | `transfer_tensor_matches_exact_signed_layer_pair_formula` | kod i test dodane; niewykonane | f509cb572ece086ecae29c884a8df32b728ba984 |
| Czynnik cienkiej warstwy | `crates/fullmag-fdm-demag/src/bloch_slab.rs` | `thin_film_p00` | stabilny czynnik `P00` przy $kh\to0$ | FDM CPU | `self_tensor_matches_closed_form_thin_film_factor`; `near_zero_and_large_k_limits_remain_finite` | kod i test dodane; niewykonane | f509cb572ece086ecae29c884a8df32b728ba984 |
| Znak i aplikacja pola demag | `crates/fullmag-fdm-demag/tests/bloch_slab.rs` | `apply_demag_field_uses_negative_tensor_sign_for_complex_amplitudes` | testuje $\mathbf H_d=-\mathsf N\mathbf M$ | FDM CPU | ten sam symbol | dodany; niewykonany | f509cb572ece086ecae29c884a8df32b728ba984 |
| Złożony operator demag | `crates/fullmag-fdm-demag/src/bloch_slab.rs` | `BlochSlabOperator` | wielowarstwowe $-\mathsf N(\mathbf k)\mathbf M$ | FDM CPU | `gamma_has_only_exact_local_normal_demagnetization`; `signed_k_sectors_are_complex_conjugates` | kod i test dodane; niewykonane | f509cb572ece086ecae29c884a8df32b728ba984 |
| Fazowany operator wymiany | `crates/fullmag-fdm-demag/src/bloch_slab.rs` | `BlochExchangeOperator` | symbol in-plane i aktywne ściany z | FDM CPU | `one_cell_seam_uses_the_periodic_discrete_exchange_symbol`; `exchange_face_operator_is_volume_weighted_hermitian`; `open_z_missing_faces_and_inactive_gaps_do_not_couple` | kod i test dodane; niewykonane | f509cb572ece086ecae29c884a8df32b728ba984 |
| Zastosowanie pola wymiany | `crates/fullmag-fdm-demag/src/bloch_slab.rs` | `apply_exchange_field` | stosuje pole wymiany do amplitud warstw | FDM CPU | `one_cell_seam_uses_the_periodic_discrete_exchange_symbol` | kod dodany; niewykonane | f509cb572ece086ecae29c884a8df32b728ba984 |
| Test czynnika własnego | `crates/fullmag-fdm-demag/tests/bloch_slab.rs` | `self_tensor_matches_closed_form_thin_film_factor` | niezależny wzór własnego tensora | FDM CPU | ten sam symbol | dodany; niewykonany | f509cb572ece086ecae29c884a8df32b728ba984 |
| Test granic k | `crates/fullmag-fdm-demag/tests/bloch_slab.rs` | `near_zero_and_large_k_limits_remain_finite` | test stabilności dla małego i dużego kh | FDM CPU | ten sam symbol | dodany; niewykonany | f509cb572ece086ecae29c884a8df32b728ba984 |
| Test transferu | `crates/fullmag-fdm-demag/tests/bloch_slab.rs` | `transfer_tensor_matches_exact_signed_layer_pair_formula` | niezależny wzór transferu i znak xz/yz | FDM CPU | ten sam symbol | dodany; niewykonany | f509cb572ece086ecae29c884a8df32b728ba984 |
| Test wzajemności transferu | `crates/fullmag-fdm-demag/tests/bloch_slab.rs` | `transfer_blocks_are_thickness_weighted_hermitian` | objętościowo ważona hermitowskość | FDM CPU | ten sam symbol | dodany; niewykonany | f509cb572ece086ecae29c884a8df32b728ba984 |
| Test punktu Gamma | `crates/fullmag-fdm-demag/tests/bloch_slab.rs` | `gamma_has_only_exact_local_normal_demagnetization` | dokładna granica k=0 | FDM CPU | ten sam symbol | dodany; niewykonany | f509cb572ece086ecae29c884a8df32b728ba984 |
| Test symbolu wymiany | `crates/fullmag-fdm-demag/tests/bloch_slab.rs` | `one_cell_seam_uses_the_periodic_discrete_exchange_symbol` | jedna komórka, fazy szwu i okresowość | FDM CPU | ten sam symbol | dodany; niewykonany | f509cb572ece086ecae29c884a8df32b728ba984 |
| Test ścian wymiany | `crates/fullmag-fdm-demag/tests/bloch_slab.rs` | `open_z_missing_faces_and_inactive_gaps_do_not_couple` | Neumann i wykluczenie szczelin | FDM CPU | ten sam symbol | dodany; niewykonany | f509cb572ece086ecae29c884a8df32b728ba984 |
| Test hermitowskości wymiany | `crates/fullmag-fdm-demag/tests/bloch_slab.rs` | `exchange_face_operator_is_volume_weighted_hermitian` | symetria w wadze Ms h | FDM CPU | ten sam symbol | dodany; niewykonany | f509cb572ece086ecae29c884a8df32b728ba984 |
| Wybór planu dla periodycznej warstwy | `crates/fullmag-plan/src/lib.rs` | `plan` | wybieranie zachowawczego widma przy `bc="floquet"` | FDM CPU | test planera | źródło | commit integracji |
| Walidacja wejścia do solvera | `crates/fullmag-plan/src/fdm.rs` | `plan_fdm_bloch_slab_eigen` | ustala obsługiwaną siatkę, materiał, warunki i sektory Blocha | FDM CPU | test planera | źródło | commit integracji |
| Widmo i jego provenance | `crates/fullmag-runner/src/fdm/spectral.rs` | `execute_fdm_eigen` | uruchamia solver warstwowy i publikuje podpisane próbki i residua | FDM CPU | test przebiegu | źródło | commit integracji |
| Sprawdzenie wyniku względem Kittela | `crates/fullmag-runner/src/lib.rs` | `fdm_bloch_slab_runs_signed_path_and_publishes_kittel_spectrum` | porównuje widmo publicznego przebiegu z rozwiązaniem jednowarstwowym | FDM CPU | ten sam symbol | bramka CI | commit integracji |
