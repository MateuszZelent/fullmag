# Ubrany współczynnik Kerra dla pojedynczego modu Blocha

- Status: referencyjny kernel CPU dla makrospinu z kwadratową energią kartezjańską; bez integracji z planerem i backendami produkcyjnymi.
- Właściciel fizyczny: dynamika magnetyzacji i zachowawcze fale spinowe.
- Podstawa wyprowadzenia: `docs/nonlinear-spinwave-eigensolver-2026-12-10/02-pelna-dokumentacja-fizyczna-i-wyprowadzenia-rownan.md`, §2.1–§2.5, w szczególności twierdzenie 2.2.

(problem-statement)=
## Problem fizyczny

Dla stabilnego, jednorodnego stanu równowagi $\mathbf m_0$ i signed wave number $k$ wyznaczamy dodatni mod liniowy $\boldsymbol\varphi_k$, jego częstość $\omega_0(k)$ oraz wiodący współczynnik przesunięcia częstotliwości od własnego obsadzenia $p=|c|^2$:

```{math}
:label: kerr-bloch-frequency
\omega(k,p)=\omega_0(k)+N^{\mathrm{eff}}(k)p+\mathcal O(p^2).
```

Implementacja jest niezależnym, małym wzorcem NumPy/SciPy dla jednego makrospinu z energią kwadratową w kartezjańskiej magnetyzacji: Zeeman, jednoskalowa anizotropia $K_{u1}$, wymiana wzdłuż signed $k$ oraz opcjonalna samosprzężona macierz demagnetyzacji $\mathsf N(k)$. Nie wykonuje obliczeń czasowych ani dopasowania częstotliwości do trajektorii. Zachowuje kierunek $k$ przy wywołaniach dla $k$ i $2k$, a dla jądra rzeczywistego wymaga $\mathsf N(-k)=\mathsf N(k)^*$.

(governing-equations)=
## Równania i normalizacja

Niech $V$ będzie objętością komórki, a $\mathsf A(k)$ hesjanem energii względem zespolonego współczynnika Fouriera magnetyzacji. W użytej referencji

```{math}
:label: kerr-bloch-energy-hessian
\mathsf A(k)=-2K_{u1}V\,\mathbf u\mathbf u^{\mathsf T}
+\mu_0M_s^2V\,\mathsf N(k)
+2A_{\mathrm{ex}}V k^2\mathsf I_3,
\qquad
\mathbf b=\mu_0M_sV\mathbf H_{\mathrm b},
\qquad
\mathcal E= -\mathbf b^{\mathsf T}\mathbf m_0+\tfrac12\mathbf m_0^{\mathsf T}\mathsf A(0)\mathbf m_0.
```

Pole jest równowagą, gdy projekcja styczna $\mathsf A(0)\mathbf m_0-\mathbf b$ znika. Oznaczamy $\lambda=\mathbf m_0^{\mathsf T}(\mathsf A(0)\mathbf m_0-\mathbf b)$. Dla prawoskrętnej ortonormalnej bazy stycznej $E=(\mathbf e_1,\mathbf e_2)$ współrzędne Darboux odtwarzają dokładnie sferę:

```{math}
:label: kerr-bloch-sphere-chart
\mathbf m(\mathbf q)=\sqrt{1-\|\mathbf q\|^2/4}\,E\mathbf q+(1-\|\mathbf q\|^2/2)\mathbf m_0,
\qquad \|\mathbf q\|<2.
```

Liniowy operator energii i forma żyrotropowa to

```{math}
:label: kerr-bloch-pencil
\mathcal H^{(2)}(k)=E^{\mathsf T}\mathsf A(k)E-\lambda\mathsf I_2,
\qquad
\mathcal J=s\begin{bmatrix}0&1\\-1&0\end{bmatrix},
\qquad
[\mathcal H^{(2)}(k)-i\omega_0(k)\mathcal J]\boldsymbol\varphi_k=0,
\qquad
\boldsymbol\varphi_k^{\mathsf H}(i\mathcal J)\boldsymbol\varphi_k=\mathcal J_{\mathrm{ref}}=2s,
\quad s=\frac{\mu_0M_sV}{\gamma_0}.
```

Wybierany jest rzeczywisty, dodatni mod o dodatniej normie Kreina. Ta normalizacja sprawia, że zespolona amplituda $c$ ma działanie fizyczne $\mathcal J_{\mathrm{ref}}p$. Dla modu kołowego $\boldsymbol\varphi=(1,-i)^{\mathsf T}$ mapa daje $p=\sin^2(\theta/2)=(1-\cos\theta)/2$.

Do drugiego rzędu magnetyzacja zawiera redukcję podłużną $\Delta m_\parallel^{(2)}=-\|\mathbf q^{(1)}\|^2/2$ oraz poprzeczne poprawki wygenerowane przez energię trzeciego rzędu. Przy $\Theta=\omega_0t-kx$, $\mathbf q^{(1)}=c\boldsymbol\varphi_ke^{i\Theta}+c^*\boldsymbol\varphi_k^*e^{-i\Theta}$, współczynniki $\mathbf f_{\rm dc}$ i $\mathbf f_2$ są pochodnymi energii sześciennej w konwencji:

```{math}
:label: kerr-bloch-forced-sectors
\mathcal H^{(2)}(0)\,\delta\mathbf q_{\rm dc}=-\mathbf f_{\rm dc},
\qquad
[\mathcal H^{(2)}(2k)-2i\omega_0(k)\mathcal J] \,\delta\mathbf q_2=-\mathbf f_2,
```

z $\langle\boldsymbol\eta,\mathbf f_{\rm dc}\rangle=\mathcal E_3[\boldsymbol\varphi_k,\boldsymbol\varphi_k^*,\boldsymbol\eta]$ oraz $\langle\boldsymbol\eta,\mathbf f_2\rangle=\mathcal E_3[\boldsymbol\varphi_k,\boldsymbol\varphi_k,\boldsymbol\eta^*]/2$. Pierwszy układ opisuje statyczne przechylenie i zmianę pola od redukcji podłużnej; drugi sumuje pełną przestrzeń dyskretną sektora $(2k,2\omega_0)$, bez obcięcia do kilku dodatkowych modów.

Wynik jest sumą trzech składników z twierdzenia 2.2:

```{math}
:label: kerr-bloch-three-channels
N^{\mathrm{eff}}=N_{4\mathrm M}^{\mathrm{dir}}+N_{\mathrm{dc}}^{(0)}+N_{2\omega}^{(3\mathrm M)},
\qquad
N_{\mathrm{dc}}^{(0)}=\frac{B_0^{\parallel}(\Delta m_{\parallel,\mathrm{dc}},\Delta m_{\parallel,\mathrm{dc}})+\mathbf f_{\rm dc}^{\mathsf T}\delta\mathbf q_{\rm dc}}{\mathcal J_{\mathrm{ref}}},
\qquad
N_{2\omega}^{(3\mathrm M)}=\frac{2\,\mathrm{Re}(\mathbf f_2^{\mathsf H}\delta\mathbf q_2)}{\mathcal J_{\mathrm{ref}}}.
```

Kod wylicza bezpośredni wkład czwartego rzędu wraz z dokładnymi wkładami podłużnymi DC i $2k$ z wielomianu energii w mapie sferycznej; dołącza następnie $\mathbf f_{\rm dc}^{\mathsf T}\delta\mathbf q_{\rm dc}$ oraz $2\,\mathrm{Re}(\mathbf f_2^{\mathsf H}\delta\mathbf q_2)$. Wymaga ścisłego lokalnego minimum w DC: osobliwy statyczny hesjan zachowuje błąd rzędu/Goldstone'a, a ujemna krzywizna jest odrzucana. Wybrany mod przy $k$ musi mieć dodatnią częstotliwość i działanie. Dla DC, $k$ i $2k$ najmniejsza krzywizna musi przekraczać próg FP64 proporcjonalny do normy hesjanu; sektor $2k$ jest sprawdzany po teście rezonansu, aby zachować `KerrBlochResonanceError` dla układu $(2k,2\omega_0)$. Oba rozwiązania liniowe przechodzą kontrolę residuum.

Dla jednorodnego modu kołowego w polu prostopadłym i czystej wymiany otrzymujemy niezależny wzorzec:

```{math}
:label: kerr-bloch-exchange-benchmark
\omega_0(k)=\gamma_0\left[H_{\mathrm b}+\frac{2A_{\mathrm{ex}}k^2}{\mu_0M_s}\right],
\qquad
N^{\mathrm{eff}}(k)=-\frac{4\gamma_0A_{\mathrm{ex}}k^2}{\mu_0M_s}.
```

Jest to pochodna dokładnego prawa $\omega(k,\theta)=\gamma_0[H_{\mathrm b}+2A_{\mathrm{ex}}k^2\cos\theta/(\mu_0M_s)]$ względem $p=(1-\cos\theta)/2$. Dla $k=0$ człon wymiany i jego przesunięcie znikają.

(symbols-and-si-units)=
## Symbole i jednostki SI

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $\omega$ | Częstotliwość kątowa | $\mathrm{rad\,s^{-1}}$ |
| $N^{\mathrm{eff}}$ | Ubrany współczynnik self-Kerr | $\mathrm{rad\,s^{-1}}$ |
| $p=|c|^2$ | Bezwymiarowe obsadzenie modu | $1$ |
| $\mathsf A(k)$ | Hesjan energii w signed sektorze Fouriera | $\mathrm J$ |
| $K_{u1}$ | Stała pierwszej anizotropii jednoosiowej | $\mathrm{J\,m^{-3}}$ |
| $\mathbf u$ | Jednostkowa oś łatwa | $1$ |
| $\mu_0$ | Przenikalność magnetyczna próżni | $\mathrm{N\,A^{-2}}$ |
| $M_s$ | Magnetyzacja nasycenia | $\mathrm{A\,m^{-1}}$ |
| $V$ | Efektywna objętość spinu | $\mathrm{m^3}$ |
| $\mathsf N(k)$ | Samosprzężony tensor demagnetyzacji Fouriera | $1$ |
| $A_{\mathrm{ex}}$ | Stała wymiany | $\mathrm{J\,m^{-1}}$ |
| $k$ | Signed wave number | $\mathrm{rad\,m^{-1}}$ |
| $\mathbf b$ | Wektor gradientu energii Zeemana | $\mathrm J$ |
| $\mathbf H_{\mathrm b}$ | Zewnętrzne pole statyczne | $\mathrm{A\,m^{-1}}$ |
| $\mathbf m$ | Magnetyzacja zredukowana | $1$ |
| $\mathbf m_0$ | Jednorodna magnetyzacja równowagi | $1$ |
| $\mathbf q$ | Kanoniczne współrzędne styczne | $1$ |
| $E$ | Zorientowana ortonormalna baza styczna | $1$ |
| $\mathcal H^{(2)}(k)$ | Hesjan energii stycznej w sektorze Fouriera k | $\mathrm J$ |
| $\mathcal J$ | Macierz żyrotropowa | $\mathrm{J\,s}$ |
| $s$ | Skala działania pojedynczego spinu | $\mathrm{J\,s}$ |
| $\gamma_0$ | Dodatni współczynnik żyromagnetyczny | $\mathrm{m\,A^{-1}\,s^{-1}}$ |
| $\boldsymbol\varphi_k$ | Dodatni mod własny Blocha | $1$ |
| $\mathcal J_{\mathrm{ref}}$ | Normalizacja działania modu | $\mathrm{J\,s}$ |
| $\delta\mathbf q_{\rm dc}$ | Statyczna odpowiedź styczna drugiego rzędu | $1$ |
| $\mathbf f_{\rm dc}$ | Wymuszenie energii sześciennej DC | $\mathrm J$ |
| $\delta\mathbf q_2$ | Odpowiedź styczna drugiej harmonicznej | $1$ |
| $\mathbf f_2$ | Wymuszenie energii sześciennej drugiej harmonicznej | $\mathrm J$ |
| $N_{4\mathrm M}^{\mathrm{dir}}$ | Bezpośredni wkład czwartego rzędu i sektora podłużnego 2k | $\mathrm{rad\,s^{-1}}$ |
| $N_{\rm dc}^{(0)}$ | Statyczna redukcja podłużna i przechył | $\mathrm{rad\,s^{-1}}$ |
| $N_{2\omega}^{(3\mathrm M)}$ | Wirtualny wkład drugiej harmonicznej | $\mathrm{rad\,s^{-1}}$ |
| $B_0^{\parallel}$ | Kwadratowa forma energii podłużnej DC | $\mathrm J$ |
| $\Delta m_{\parallel,\rm dc}$ | Statyczna redukcja magnetyzacji podłużnej | $1$ |
| $\theta$ | Kąt kołowej precesji stożkowej | $\mathrm{rad}$ |

(assumptions-and-validity)=
## Założenia i zakres ważności

- Energia jest kwadratowa względem kartezjańskiej magnetyzacji; anizotropia zawiera wyłącznie $K_{u1}$. Mapa sferyczna jest rozwinięta do dokładnego stopnia potrzebnego dla pochodnych energii trzeciego i czwartego rzędu.
- Model ma jeden efektywny spin, jednorodne $M_s,V,\gamma_0$, jedną gałąź dodatniego modu oraz signed wave number w jednym kierunku. Nie reprezentuje rozkładu profilu przez grubość ani wielopasmowej struktury FEM/FDM.
- Demagnetyzacja jest opcjonalną samosprzężoną macierzą Fouriera. Musi spełniać $\mathsf N(-k)=\mathsf N(k)^*$; kod weryfikuje tożsamość i nie zastępuje signed $k$ przez $|k|$.
- Wynik dotyczy małego działania i wymaga krzywizn dodatnich z marginesem na błąd zaokrągleń FP64 w sektorach $0$, $k$ i $2k$, a także separacji od rezonansu $2\omega_0(k)=\omega_\mu(2k)$. W pobliżu rezonansu perturbacja jednomodowa nie jest miarodajna i kernel zgłasza `KerrBlochResonanceError`; siodło w DC lub niepewna krzywizna przy $2k$ są odrzucane.
- Brak tłumienia Gilberta, DMI, wyższych anizotropii, sprzężenia międzyspinowego, niejednorodnej tekstury, pól dynamicznych i nieliniowości materiałowych.

## Interpretacja solverów

| Solver | Urządzenie | Status | Zakres |
|---|---|---|---|
| FDM | CPU | Nieobsługiwane jako solver FDM | Osobny NumPy/SciPy wzorzec jednego spinu; brak komórkowego assembly i integracji FDM. |
| FDM | GPU | Nieobsługiwane | Brak kernela CUDA i testu urządzenia. |
| FEM | CPU | Nieobsługiwane | Brak dyskretyzacji elementów skończonych, siatki przekroju i assembly operatora. |
| FEM | GPU | Nieobsługiwane | Brak operatora FEM GPU i walidacji na urządzeniu. |

Kod referencyjny jest wyłącznie CPU NumPy/SciPy. Nie deklaruje parytetu solverów ani wykonania na GPU.

(python-api)=
## Python API

API jest jawnie niskopoziomowym modułem analitycznym `fullmag.analysis.kerr_bloch`; nie jest konstruktorem symulacji DSL. Model przyjmuje:

| Parametr | Typ | Domyślna wartość | Jednostka SI | Walidacja | Znaczenie | Obsługa backendu | ProblemIR |
|---|---|---|---|---|---|---|---|
| QuadraticMicromagneticModel.saturation_magnetization_a_per_m | float | wymagane | $\mathrm{A\,m^{-1}}$ | skończone i dodatnie | Magnetyzacja nasycenia $M_s$ | referencyjny CPU | None; analysis utility |
| QuadraticMicromagneticModel.volume_m3 | float | wymagane | $\mathrm{m^3}$ | skończone i dodatnie | Objętość efektywna spinu $V$ | referencyjny CPU | None; analysis utility |
| QuadraticMicromagneticModel.gamma0_m_per_a_s | float | wymagane | $\mathrm{m\,A^{-1}\,s^{-1}}$ | skończone i dodatnie | Dodatni współczynnik żyromagnetyczny $\gamma_0$ | referencyjny CPU | None; analysis utility |
| QuadraticMicromagneticModel.bias_field_a_per_m | ArrayLike[3] | wymagane | $\mathrm{A\,m^{-1}}$ | trzy skończone składowe; pole może równoważyć oblique $K_{u1}$ | Statyczne pole Zeemana $\mathbf H_{\mathrm b}$ | referencyjny CPU | None; analysis utility |
| QuadraticMicromagneticModel.exchange_stiffness_j_per_m | float | 0 | $\mathrm{J\,m^{-1}}$ | skończone i nieujemne | Izotropowa stała wymiany $A_{\mathrm{ex}}$ | referencyjny CPU | None; analysis utility |
| QuadraticMicromagneticModel.uniaxial_anisotropy_j_per_m3 | float | 0 | $\mathrm{J\,m^{-3}}$ | skończone; dowolny znak | Stała pierwszej anizotropii jednoosiowej $K_{u1}$ | referencyjny CPU | None; analysis utility |
| QuadraticMicromagneticModel.easy_axis | ArrayLike[3] | (0,0,1) | $1$ | skończony niezerowy wektor, normalizowany w konstruktorze | Jednostkowa oś łatwa $\mathbf u$ | referencyjny CPU | None; analysis utility |
| QuadraticMicromagneticModel.demag_tensor | ArrayLike[3,3] \| Callable[[float], ArrayLike[3,3]] \| None | None | $1$ | skończona macierz hermitowska; wartość statyczna musi być rzeczywista, funkcja spełnia $N(-k)=N(k)^*$ | Samosprzężony tensor demagnetyzacji $\mathsf N(k)$ | referencyjny CPU | None; analysis utility |
| compute_kerr_bloch.equilibrium_m | ArrayLike[3] | wymagane | $1$ | skończony niezerowy wektor, normalizowany i sprawdzany jako stan stacjonarny | Jednorodny stan równowagi $\mathbf m_0$ | referencyjny CPU | None; analysis utility |
| compute_kerr_bloch.k_rad_per_m | float | wymagane | $\mathrm{rad\,m^{-1}}$ | skończona wartość signed; znak jest zachowany dla $k$ i $2k$ | Signed wave number Blocha $k$ | referencyjny CPU | None; analysis utility |
| compute_kerr_bloch.rank_rtol | float | 1e-12 | $1$ | skończone w $(0,1)$ | Względny próg singular value hesjanu DC | referencyjny CPU | None; analysis utility |
| compute_kerr_bloch.resonance_rtol | float | 1e-10 | $1$ | skończone w $(0,1)$ | Względny próg odrzucenia osobliwego ołówka $2k,2\omega$ | referencyjny CPU | None; analysis utility |
| compute_kerr_bloch.residual_rtol | float | 1e-10 | $1$ | skończone w $(0,1)$ | Maksymalny względny residuum obu układów wymuszonych | referencyjny CPU | None; analysis utility |
| KerrBlochResult.action_for_cone.theta_rad | float | wymagane | $\\mathrm{rad}$ | skończone w $[0,\pi]$ | Maksymalny kąt stożka używany do wyznaczenia wiodącego działania p | referencyjny CPU | None; analysis utility |
| KerrBlochResult.frequency_at_action.action | float | wymagane | $1$ | skończone i nieujemne | Bezwymiarowe działanie p dla przesunięcia częstotliwości w pierwszym rzędzie | referencyjny CPU | None; analysis utility |

Funkcja `compute_kerr_bloch(model, *, equilibrium_m, k_rad_per_m, rank_rtol=1e-12, resonance_rtol=1e-10, residual_rtol=1e-10)` zwraca `KerrBlochResult`. Wektor równowagi musi być skończony i niezerowy; funkcja normalizuje go i sprawdza stacjonarność; `k_rad_per_m` jest dowolnym skończonym signed wave number. Tolerancje muszą być dodatnie. Funkcja wymaga dodatnio określonego hesjanu stycznego w sektorach $0$, $k$ i $2k$ do rozdzielczości FP64, a dla wybranego $k$ także rzeczywistego dodatniego modu o dodatnim działaniu. Osobliwość DC zgłasza istniejący błąd rzędu, rezonans harmoniczny — `KerrBlochResonanceError`, a siodło w $0$, $k$ lub $2k$ — `KerrBlochError`; odrzucane są też niezgodne residua. Kernel nie dopasowuje danych.

Wynik zawiera $\omega_0,N^{\mathrm{eff}}$, znormalizowany $\boldsymbol\varphi_k$, $\mathcal J_{\mathrm{ref}}$, trzy wkłady Kerra, $\mathbf f_{\rm dc},\mathbf f_2$, obie odpowiedzi, najmniejszą wartość singularną układu dynamicznego i względne residua. `action_for_cone(theta_rad)` przelicza maksymalny kąt na $p$ przez półosi modalnej; `frequency_at_action(action)` zwraca liniowe przybliżenie $\omega_0+N^{\mathrm{eff}}p$. Dla kołowej precesji stosuje się dokładnie $p=(1-\cos\theta)/2$.

Przykład wykonywalny: [`examples/kerr_bloch_oblique_macrospin.py`](../../examples/kerr_bloch_oblique_macrospin.py). Jest to niezależny model referencyjny, a nie skrypt uruchamiający publiczne `fm.study`.

```python
# %% Build a balanced oblique uniaxial equilibrium.
import numpy as np
from fullmag.analysis.kerr_bloch import MU0, QuadraticMicromagneticModel, compute_kerr_bloch

Ms = 4.0e5
V = 1.0e-24
gamma0 = 2.21e5
Ku1 = 2.0e5
axis_angle = 0.52
Hz = 9.0e5
Hx = -2.0 * Ku1 * np.sin(axis_angle) * np.cos(axis_angle) / (MU0 * Ms)
model = QuadraticMicromagneticModel(
    saturation_magnetization_a_per_m=Ms,
    volume_m3=V,
    gamma0_m_per_a_s=gamma0,
    bias_field_a_per_m=[Hx, 0.0, Hz],
    exchange_stiffness_j_per_m=1.2e-11,
    uniaxial_anisotropy_j_per_m3=Ku1,
    easy_axis=[np.sin(axis_angle), 0.0, np.cos(axis_angle)],
)

# %% Resolve the signed-k mode and its DC and 2omega dressing.
result = compute_kerr_bloch(
    model, equilibrium_m=[0.0, 0.0, 1.0], k_rad_per_m=3.0e7,
)
p = result.action_for_cone(np.deg2rad(8.0))
print(result.angular_frequency_rad_s, result.kerr_coefficient_rad_s * p)
print(result.direct_kerr_rad_s, result.dc_kerr_rad_s, result.second_harmonic_kerr_rad_s)
assert result.dc_relative_residual < 1e-10
assert result.second_harmonic_relative_residual < 1e-10
```

(problem-ir)=
## ProblemIR

Brak zmiany `ProblemIR`. Kernel przyjmuje jawny model referencyjny, wektor równowagi i signed $k$, a zwraca lokalny wynik analizy. Nie tworzy `Study`, nie planuje realizacji i nie przypisuje żądanego silnika ani rozwiązanego urządzenia.

(round-trip-and-failure-semantics)=
## Normalizacja i błędy

Ten moduł nie przyjmuje ani nie zapisuje żądanego intentu solvera; jego requested intent to wyłącznie jawne $\mathbf m_0$ i signed $k$. Resolved execution jest zawsze lokalnym CPU NumPy/SciPy i nie uruchamia planera ani backendu Fullmag. Validation errors są zgłaszane dla nierównowagi, niehermitowskiego lub niespójnego signed demag, utraty rzędu, braku dodatniego modu, rezonansu oraz zbyt dużego residuum. Unsupported combinations obejmują FEM/FDM production, GPU, kilka modów, wyższe interakcje i każdą konfigurację spoza opisanego modelu kwadratowego.


Model normalizuje oś łatwą i wektor równowagi. Macierz demagnetyzacji zachowuje signed-k, musi być hermitowska oraz spełniać sprzężoną relację przy zmianie znaku. Nie są dopuszczane NaN, nieskończoności, tensor o nieprawidłowym kształcie, niejednostkowa oś poza zerowym wektorem, nierównowagowy $\mathbf m_0$, ujemna częstość dodatniej gałęzi, utrata rzędu statycznego hesjanu, rezonans trójmagnonowy ani nadmierne residuum. Nie ma serializacji ani round-trip IR.

(discrete-realization)=
## Dyskretna realizacja referencyjna

Dla współczynnika Fouriera $\mathbf m_h$ energia kwadratowa jest sumowana z hesjanem $\mathsf A(hk)$. Nieliniowe wierzchołki nie są przybliżane różnicą skończoną ani dopasowaniem trajektorii: wynikają z wielomianowych składników mapy sferycznej do trzeciego i czwartego stopnia. Wymuszenia DC i $2k$ uzyskuje się jako współczynniki kierunkowe energii trzeciego stopnia. Układ statyczny oraz zespolony układ $2k,2\omega$ są rozwiązywane bezpośrednio przez LAPACK/SciPy; resztę normuje się przez maksimum normy prawej strony oraz operatora razy odpowiedź.

(implementation-mapping)=
## Implementacja

| Równanie / twierdzenie | Ścieżka + symbol | Odpowiedzialność |
|---|---|---|
| Hesjan, pole kwadratowe, signed-k | `packages/fullmag-py/src/fullmag/analysis/kerr_bloch.py::QuadraticMicromagneticModel` | Zeeman, $K_{u1}$, wymiana $k^2$, opcjonalny hermitowski tensor demagnetyzacji i test relacji $k\leftrightarrow-k$. |
| Ołówek, wybór i normalizacja modu | `packages/fullmag-py/src/fullmag/analysis/kerr_bloch.py::compute_kerr_bloch` | Dodatnia częstość, norma działania $\varphi^H iJ\varphi=2s$, kontrola równowagi i rzędu. |
| Wierzchołki i trzy kanały | `packages/fullmag-py/src/fullmag/analysis/kerr_bloch.py::_energy_orders`, `KerrBlochResult` | Dokładne stopnie mapy oraz rozdzielenie direct/DC/$2\omega$. |
| Benchmark wymienny | `packages/fullmag-py/tests/test_kerr_bloch.py::test_exchange_matches_exact_circular_cone_law` | Weryfikacja $\omega_0$, znaku $N$ i relacji $p(\theta)$. |
| Przypadek anizotropowy | `packages/fullmag-py/tests/test_kerr_bloch.py::test_oblique_uniaxial_state_exercises_both_dressing_channels` | Niezależne, niezerowe kanały DC i drugiej harmonicznej oraz residua solve. |
| Przykład użytkowy | `examples/kerr_bloch_oblique_macrospin.py::main` | Obliczenie signed-k i raport składników. |

(validation)=
## Walidacja

- Analiza symboliczna i test liczbowy kołowego modu wymiennego: $N=-4\gamma_0 A_{\mathrm{ex}}k^2/(\mu_0M_s)$, $N(0)=0$, a częstość liniowa ma dokładny znak i skalę z wymiany.
- Test modu eliptycznego z oblique $K_{u1}$: obie poprawki drugiego rzędu są niezerowe; bezpośrednia kontrola residuum potwierdza oba układy liniowe.
- Testy odrzucenia złej równowagi, błędnej hermitowskości, utraty rzędu oraz bliskiego rezonansu.
- Walidacja strukturalna tej noty i mapy: `python3 .agents/skills/scientific-documentation-contract/scripts/validate_scientific_docs.py docs/physics/0848-kerr-bloch-mode.source-map.json --repo-root .`.

Wszystkie dowody dotyczą wyłącznie modelu makrospinowego w FP64 na CPU. Nie są walidacją `LayeredFilmField`, wielowarstwowej siatki, produkcyjnego FDM/FEM ani GPU.

Dla anizotropii ukośnej dodatkowy test oblicza orbitę z pełnego
równania LLG z zadanym działaniem $p=2\cdot10^{-5}$. Porównanie
przy $k=0$ i $k=\pm3\cdot10^7\,\mathrm{rad\,m^{-1}}$ daje
względną różnicę nachyleń Kerra do $2{,}6\cdot10^{-6}$.
Pole wymiany w teście pełnej orbity używa oddzielnego operatora
Fouriera.

(limitations)=
## Ograniczenia i dalsze etapy

Nie ma cross-Kerra, wielu gałęzi, wymiany poprzecznej pomiędzy komórkami, profilu przez grubość, warunku Blocha FEM/FDM, DMI, tłumienia, API stage/IR, planera, zapisu sesji ani provenance runtime. Następnym etapem jest niezależna weryfikacja kanałów dla rzeczywistego operatora filmu/macierzy wielokomórkowej, a potem integracja z kwalifikowanymi assembly FDM i FEM. Kernel pozostaje refencyjny CPU, dopóki takie etapy nie przejdą osobnych testów i walidacji.

## Checklista kompletności

- [x] Problem, równania i jawne jednostki SI.
- [x] Założenia, zakres signed-k, API, brak zmiany IR i semantyka błędów.
- [x] Osobne stany czterech lanes i status CPU/GPU.
- [x] Benchmark analityczny i plan kontroli obu układów liniowych.
- [x] Źródła i testy zakotwiczone stabilnym symbolem.
- [ ] Integracja z produkcyjnymi solverami i niezależna walidacja wielokomórkowa.

(scientific-bibliography)=
## Bibliografia naukowa

1. A. N. Slavin i V. S. Tiberkevich, “Nonlinear auto-oscillator theory of microwave generation by spin-polarized current,” *IEEE Transactions on Magnetics* 45, 1875–1918 (2009), [doi:10.1109/TMAG.2008.2011350](https://doi.org/10.1109/TMAG.2008.2011350). Równanie makrospinowe i nieliniowe przesunięcie częstotliwości.
2. B. A. Kalinikos i A. N. Slavin, “Theory of dipole-exchange spin wave spectrum for ferromagnetic films with mixed exchange boundary conditions,” *Journal of Physics C* 19, 7013 (1986), [doi:10.1088/0022-3719/19/35/014](https://doi.org/10.1088/0022-3719/19/35/014). Kontekst dipolo-wymiennych operatorów Fouriera.
3. Pełne wyprowadzenie trójkanałowego ubranego współczynnika oraz benchmarków: `docs/nonlinear-spinwave-eigensolver-2026-12-10/02-pelna-dokumentacja-fizyczna-i-wyprowadzenia-rownan.md`, §2.1–§2.5, twierdzenie 2.2.

(source-code-index)=
## Indeks kodu źródłowego

| Teza / równanie | Źródło i symbol | Test | Status dowodu |
|---|---|---|---|
| $\mathsf A(k)$, pole Zeemana, wymiany i $K_{u1}$ | `packages/fullmag-py/src/fullmag/analysis/kerr_bloch.py::QuadraticMicromagneticModel.quadratic_hessian` | `test_kerr_bloch.py::test_exchange_matches_exact_circular_cone_law` | CPU macrospin reference. |
| Norma działania i dodatni mod | `packages/fullmag-py/src/fullmag/analysis/kerr_bloch.py::compute_kerr_bloch` | `test_kerr_bloch.py::test_exchange_matches_exact_circular_cone_law` | Generalized 2x2 eigenproblem. |
| Trzy kanały $N^{\mathrm{eff}}$ i oba wymuszone solves | `packages/fullmag-py/src/fullmag/analysis/kerr_bloch.py::compute_kerr_bloch` | `test_kerr_bloch.py::test_oblique_uniaxial_state_exercises_both_dressing_channels` | Bez dopasowania; oba residuale mierzone. |
| Sfera i amplituda kołowa | `packages/fullmag-py/src/fullmag/analysis/kerr_bloch.py::action_for_cone` | `test_kerr_bloch.py::test_exchange_matches_exact_circular_cone_law` | Dokładne dla kołowego modu; wiodący rząd dla modu eliptycznego. |
| Przesunięcie pierwszego rzędu | `packages/fullmag-py/src/fullmag/analysis/kerr_bloch.py::frequency_at_action` | `test_kerr_bloch.py::test_exchange_matches_exact_circular_cone_law` | Wynik liniowy w $p$, bez wyższych rzędów. |
| Stabilność DC i sektora $2k$ | `packages/fullmag-py/src/fullmag/analysis/kerr_bloch.py::compute_kerr_bloch` | `test_kerr_bloch.py::test_rejects_dc_saddle_even_when_requested_k_mode_is_stable`, `test_kerr_bloch.py::test_rejects_unstable_second_harmonic_hessian` | Odrzucenie siodła DC i ujemnej krzywizny w $2k$. |
| Test stabilności DC i $2k$ | `packages/fullmag-py/tests/test_kerr_bloch.py` | `test_rejects_dc_saddle_even_when_requested_k_mode_is_stable` | Regresja siodła DC i kontrola dodatniego hesjanu harmonicznego. |
| Dodatnia określoność sektora $k$ | `packages/fullmag-py/tests/test_kerr_bloch.py` | `test_rejects_nonminimum_k_sector_with_chiral_positive_frequencies` | Odrzucenie chiralnego widma o dwóch dodatnich częstościach i przeciwnych działaniach, gdy hesjan jest nieokreślony. |
| Krzywizna $2k$ przy granicy FP64 | `packages/fullmag-py/tests/test_kerr_bloch.py` | `test_rejects_unresolved_zero_curvature_at_two_k` | Odrzucenie zerowej krzywizny nierozróżnialnej od błędu zaokrągleń. |
| Ujemna krzywizna $2k$ | `packages/fullmag-py/tests/test_kerr_bloch.py` | `test_rejects_unstable_second_harmonic_hessian` | Odrzucenie siodła w sektorze drugiej harmonicznej. |

| Porównanie Kerra z orbitą pełnego LLG dla trzech podpisanych sektorów | `packages/fullmag-py/tests/test_kerr_bloch.py::test_three_channel_kerr_predicts_slope_of_full_llg_orbit` | Niezależny operator pola w bazie Fouriera | Referencyjny CPU, błąd nachylenia do $2{,}6\cdot10^{-6}$. |

Kod nie jest jeszcze kwalifikowany jako produkcyjny FDM/FEM ani GPU.
