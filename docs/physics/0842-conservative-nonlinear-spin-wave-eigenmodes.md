# Zachowawcze nieliniowe mody własne fal spinowych

- Status: zaimplementowana referencja Tier 2A
- Właściciel kontraktu: dynamika magnetyzacji
- Podstawa: rozdział 02 §1.3, §3.1–3.3 pakietu nonlinear-spinwave-eigensolver-2026-12-10

(problem-statement)=
## Problem fizyczny

Szukamy niestacjonarnej orbity okresowej $\mathbf m(\tau)$ i jej częstotliwości $\omega$ dla ustalonych materiałów, geometrii oraz warunków przestrzennych. Fazę definiujemy jako $\tau=\omega t$ albo $\tau=\omega t-\mathbf k\cdot\mathbf r$ dla fali biegnącej w ośrodku o odpowiedniej symetrii. Zmiana amplitudy może zmieniać cały profil orbity. W dynamice zamkniętej Tier 2A obowiązują $\alpha=0$, statyczne pole oraz brak momentów niekonserwatywnych.

(governing-equations)=
## Równanie i działanie

```{math}
:label: nonlinear-conservative-orbit
\omega \mathbf m_\tau=-\gamma_0\mathbf m\times\mathbf H_{\rm eff}[\mathbf m],
\qquad |\mathbf m|=1,
\qquad \mathbf m(\tau+2\pi)=\mathbf m(\tau).
```

Dla bieguna $\mathbf m_0$ stałego względem fazy i zorientowanej bazy stycznej $E$ przyjmujemy

```{math}
:label: nonlinear-lambert-map
\mathbf m(\mathbf Q)=\sqrt{1-\|\mathbf Q\|^2/4}\,E\mathbf Q
+ (1-\|\mathbf Q\|^2/2)\mathbf m_0,
\qquad \|\mathbf Q\|<2.
```

W modelu dyskretnym ze spinowymi wagami $s_j$ działanie orbity i warunek własny to

```{math}
:label: nonlinear-orbit-action
\mathcal I[\mathbf Q]=\frac{1}{4\pi}\sum_j s_j
\int_0^{2\pi}(Q_{j1}Q'_{j2}-Q_{j2}Q'_{j1})\,d\tau,
\qquad
\delta(\overline{\mathcal E}-\omega\mathcal I)=0.
```

(symbols-and-si-units)=
## Symbole i jednostki SI

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $\omega$ | Częstotliwość kątowa | $\mathrm{rad\,s^{-1}}$ |
| $t$ | Czas | $\mathrm{s}$ |
| $\tau$ | Faza | $\mathrm{rad}$ |
| $\mathbf m$ | Magnetyzacja zredukowana | $1$ |
| $\mathbf m_0$ | Biegun mapy | $1$ |
| $E$ | Zorientowana baza styczna | $1$ |
| $\mathbf Q$ | Współrzędne kanoniczne Lamberta | $1$ |
| $\gamma_0$ | Dodatni współczynnik żyromagnetyczny dla pola w $\mathrm{A\,m^{-1}}$ | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\mathbf H_{\rm eff}$ | Pole efektywne pełnej konfiguracji magnetyzacji | $\mathrm{A\,m^{-1}}$ |
| $s_j$ | Waga działania spinu $j$ | $\mathrm{J\,s}$ |
| $j$ | Indeks spinu | $1$ |
| $\overline{\mathcal E}$ | Średnia energia orbity | $\mathrm{J}$ |
| $\mathcal I$ | Działanie orbity | $\mathrm{J\,s}$ |
| $\mathbf k$ | Wektor falowy | $\mathrm{rad\,m^{-1}}$ |
| $\mathbf r$ | Położenie | $\mathrm{m}$ |
| $K$ | Rząd obcięcia szeregu Fouriera | $1$ |
| $M_{s,j}$ | Magnetyzacja nasycenia spinu $j$ | $\mathrm{A\,m^{-1}}$ |
| $V_j$ | Objętość przypisana do spinu $j$ | $\mathrm{m^3}$ |
| $\mu_0$ | Przenikalność magnetyczna próżni | $\mathrm{N\,A^{-2}}$ |

(assumptions-and-validity)=
## Założenia

Waga $s_j$ wynosi $\mu_0 M_{s,j}V_j/\gamma_0$. Działanie w ogólnym przypadku zależy od zamkniętej trajektorii na sferze. Z chwilową utratą magnetyzacji wzdłuż $\mathbf m_0$ można je utożsamić dla precesji kołowej o stałym kącie. Dla bieguna w antypodzie atlas wymaga zmiany mapy i ponownej walidacji. Pierwsza implementacja przyjmuje biegun stały oraz odrzuca wyjście poza mapę.

(discrete-realization)=
## Dyskretyzacja i kontrola zbieżności

Szereg Fouriera obcina współrzędne $\mathbf Q$, a pole efektywne liczone jest po dokładnej rekonstrukcji $\mathbf m$. Na siatce fazowej obliczamy pełny gradient energii przez pochodną mapy i pole efektywne. Rozwiązanie zyskuje określoną amplitudę przez warunek działania i określoną fazę przez warunek ortogonalności do pochodnej orbity startowej. Zmienna pomocnicza w kierunku pochodnej fazowej domyka układ Newtona. Jej mała wartość jest kontrolą pomocniczą.

O akceptacji decyduje także względne residuum pełnego LLG na niezależnej, zagęszczonej i przesuniętej siatce fazowej, bez zmiennej pomocniczej. Mała norma rzutu Galerkina i wartość ostatniej zachowanej harmonicznej mogą współwystępować z dużym błędem dynamiki. Metody kwadraturowe z $4K+1$ punktami są dobrym wyborem startowym dla skończonych wielomianów trzeciego stopnia. Dokładna rekonstrukcja sferyczna i wyższe człony energii wymagają kontroli zbieżności kwadratury i liczby harmonicznych osobno.

### Film i wielowarstwa 1D wzdłuż grubości

Dla ośrodka niezmiennego translacyjnie w płaszczyźnie każda harmoniczna niesie wektor $h\mathbf k$. Warstwę reprezentują komórki o stałym namagnesowaniu w przedziale grubości. Dla $a=|h\mathbf k|>0$ rozwiązanie magnetostatyki w nieograniczonej przestrzeni używa jądra $G_a(z)=\exp(-a|z|)/(2a)$ i średniej pola po komórce docelowej. Pary komórek są sprzęgane również przez niemagnetyczne odstępy. Dla $h\mathbf k=0$ pole jest pionowe i lokalne, $H_{d,z}=-M_z$.

Wymiana wzdłuż grubości używa strumieni na wspólnych ściankach z harmonicznie uśrednionym $A_{\rm ex}$. W płaszczyźnie działa ciągły symbol $-|h\mathbf k|^2$. Nieciągłość podłoża albo odstęp rozłącza strumień wymiany przy zachowaniu sprzężenia magnetostatycznego. Interfejsowe DMI w konwencji Fullmaga oblicza człony $\nabla_\parallel m_z-(\nabla_\parallel\cdot\mathbf m_\parallel)\hat z$ z gradientem $-ih\mathbf k$ i współczynnikiem $2D_{\rm ind}/(\mu_0 M_s)$. Swobodne powierzchnie filmu mają normalne równoległe do osi interfejsowej, więc na tych powierzchniach wkład DMI do naturalnego warunku brzegowego znika.

`LayeredFilmField` przyjmuje przedziały komórek w $\mathrm m$, $M_s$ i statyczne pole polaryzujące w $\mathrm{A\,m^{-1}}$, $\mathbf k$ w $\mathrm{rad\,m^{-1}}$, $A_{\rm ex}$ w $\mathrm{J\,m^{-1}}$ oraz $D_{\rm ind}$ w $\mathrm{J\,m^{-2}}$. Realizacja obejmuje jednorodne parametry wewnątrz komórki, wymianę, pole Zeemana, demagnetyzację i DMI. Pole zwracane jest w $\mathrm{A\,m^{-1}}$ i może być przekazane do `solve_conservative_orbit`.

(implementation-mapping)=
## Realizacja

| Tor | Zakres |
|---|---|
| FDM CPU | Model referencyjny dla stanów komórkowych, w tym fali biegnącej w wielowarstwie. Integracja z natywnym backendem stanowi kolejny etap. |
| FDM GPU | Planowany solver macierzowo swobodny. |
| FEM CPU | Planowana integracja z nieliniową słabą postacią LLG i polem Poissona. |
| FEM GPU | Planowana integracja z natywną realizacją FEM. |


(python-api)=
## Python

Przykład referencyjny wykonuje się z NumPy i SciPy. Operuje na jednym dyskretnym spinie.

```python
# %% Stan początkowy o wychyleniu 60°
import numpy as np
from fullmag.analysis.nonlinear_eigenmodes import solve_conservative_orbit

phase = 2 * np.pi * np.arange(64) / 64
angle = np.pi / 3
seed = np.column_stack((
    np.sin(angle) * np.cos(phase),
    np.sin(angle) * np.sin(phase),
    np.full_like(phase, np.cos(angle)),
))[:, None, :]

# %% Obliczenie orbity i okresu
def zeeman_field(m, phase_rad):
    return np.broadcast_to([0.0, 0.0, 2000.0], m.shape)

orbit = solve_conservative_orbit(
    zeeman_field, seed, reference_m=[[0, 0, 1]], gamma0_m_per_a_s=2.21e5,
    spin_action_j_s=3e-26, frequency_seed_rad_s=4.4e8, harmonics=2,
)
assert np.isclose(orbit.angular_frequency_rad_s, 4.42e8, rtol=1e-12)
assert orbit.relative_llg_residual < 1e-10
```

| Parametr | Typ | Domyślny | SI | Walidacja | Znaczenie | Wykonanie | ProblemIR |
|---|---|---|---|---|---|---|---|
| `effective_field` | Callable | wymagany | $\mathrm{A\,m^{-1}}$ | Skończone pole w kształcie magnetyzacji | Operator pola zachowawczego | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `seed_m` | ArrayLike | wymagany | $1$ | Wektory jednostkowe na równomiernej siatce fazowej od zera | Orbita startowa w postaci [faza, spin, składowa] | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `reference_m` | ArrayLike | wymagany | $1$ | Wektor jednostkowy dla każdego spinu | Stałe bieguny mapy | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `gamma0_m_per_a_s` | float | wymagany | $\mathrm{m\,A^{-1}\,s^{-1}}$ | Dodatni, skończony | Skala precesji | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `spin_action_j_s` | ArrayLike | wymagany | $\mathrm{J\,s}$ | Dodatni skalar albo jedna dodatnia waga na spin | Waga działania w modelu przestrzennym | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `frequency_seed_rad_s` | float | wymagany | $\mathrm{rad\,s^{-1}}$ | Dodatnia, skończona | Przybliżenie startowe częstości | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `harmonics` | int | 8 | $1$ | Co najmniej jeden i co najmniej $2K+1$ próbek startowych | Liczba dodatnich harmonicznych | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `phase_samples` | int lub None | max(8K+1, 64) | $1$ | Przynajmniej $4K+1$ punktów dla całkowitego wejścia | Liczba faz używanych do rzutowania residuum | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `action_j_s` | float lub None | działanie obciętej orbity startowej | $\mathrm{J\,s}$ | Dodatnie, skończone | Zadana wartość działania orbity | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `residual_rtol` | float | 1e-8 | $1$ | W przedziale $(0,1)$ | Tolerancja względnego pełnego residuum | Referencja CPU | Wywołanie lokalne poza ProblemIR |
| `max_evaluations` | int | 2000 | $1$ | Dodatnia liczba całkowita | Limit wywołań residuum przez korektor MINPACK | Referencja CPU | Wywołanie lokalne poza ProblemIR |

(problem-ir)=
## ProblemIR

Funkcja referencyjna przyjmuje pole jako wywołanie Pythona. Ten kontrakt nie dodaje typu etapu ani wpisu `ProblemIR`. Brak zmian w planerze, UI i skrypcie eksportowanym ze studium.

(round-trip-and-failure-semantics)=
## Semantyka wykonania i błędów

Requested intent określa model zachowawczy, działanie i rozdzielczość fazową. Resolved execution to referencja CPU. Validation errors obejmują niezgodność kształtów i jednostkowej normy, złą częstotliwość początkową lub niepoprawne harmoniczne. Unsupported combinations w tej funkcji obejmują niekonserwatywne pola RF i momenty prądowe. Brak zbieżności albo opuszczenie mapy zgłaszane jest jako `OrbitConvergenceError`.

(validation)=
## Weryfikacja

Testy obejmują stożek Larmora, niezależne całkowanie anizotropowej orbity makrospinu, odrzucenie fałszywej zbieżności przy $K=2$, falę wymienną o niezerowym $k$ oraz niezależną integrację wszystkich 24 spinów anharmonicznej fali biegnącej. Dla warstw sprawdzono granicę Kittela, harmoniczne demagnetyzacji i odwrócenie wektora falowego z DMI. FEM ani GPU nie przeszły kwalifikacji.

(limitations)=
## Ograniczenia

Wykorzystany korektor gęsty jest przeznaczony dla małych układów. Pojedynczy przebieg koryguje wskazaną gałąź okresową przy dodatnim działaniu w obrębie jednej mapy. Należy sprawdzić zbieżność zmieniając $K$ i liczbę faz. Przypadek niestacjonarny przy skończonym kroku przez biegun przeciwny wymaga innej mapy.
(scientific-bibliography)=
## Źródła


- C. G. Gray, G. Karl, V. A. Novikov, *Progress in Classical and Quantum Variational Principles*, [arXiv:physics/0312071](https://arxiv.org/abs/physics/0312071).
- F. J. Muñoz-Almaraz i in., *Continuation of periodic orbits in conservative and Hamiltonian systems*, [Physica D 181, 1–38](https://doi.org/10.1016/S0167-2789(03)00097-6).


(source-code-index)=
## Mapa kodu

| Plik | Symbol | Odpowiedzialność |
|---|---|---|
| `packages/fullmag-py/src/fullmag/analysis/nonlinear_eigenmodes.py` | `solve_conservative_orbit` | Obliczenie i weryfikacja orbity pełnego LLG. |
| `packages/fullmag-py/src/fullmag/analysis/nonlinear_eigenmodes.py` | `_lambert` | Dokładna rekonstrukcja magnetyzacji w otwartej mapie. |
| `packages/fullmag-py/src/fullmag/analysis/nonlinear_eigenmodes.py` | `_action_density` | Wyznaczenie działania okresowej orbity. |
| `packages/fullmag-py/tests/test_nonlinear_eigenmodes.py` | `test_anharmonic_travelling_wave_closes_on_ring` | Porównanie pełnej trajektorii fali z integracją czasową. |
| `packages/fullmag-py/src/fullmag/analysis/nonlinear_spin_wave_film.py` | `class LayeredFilmField` | Pola we wszystkich sektorach harmonicznych filmu. |
