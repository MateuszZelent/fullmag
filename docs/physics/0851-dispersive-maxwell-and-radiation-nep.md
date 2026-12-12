# Prądy wirowe i porty radiacyjne w dyspersyjnym zagadnieniu własnym

(problem-statement)=

Eliminacja liniowego pola zewnętrznego pozostawia operator zależny
od częstości. W konwencji $\exp(+\mathrm i\omega t)$ amplituda
tłumiona ma $\operatorname{Im}\omega>0$. Referencje poniżej przyjmują
złożone dyskretne macierze i zwracają wkład energetyczny do ołówka.

(governing-equations)=

W przybliżeniu magnetokwazistatycznym przestrzeń krawędziowa po
usunięciu jądra cechowania ma dodatnią sztywność rotacji $K$ i
półdodatnią macierz przewodności $M_\sigma$. Odpowiedź na magnetyzację
$\psi$ spełnia $(K+\mathrm i\omega M_\sigma)a=C\psi$. Po odjęciu
statycznej magnetostatyki dostajemy

```{math}
:label: eddy-static-subtracted
\Sigma_{\rm eddy}(\omega)=C^\dagger
  [K^{-1}-(K+\mathrm i\omega M_\sigma)^{-1}]C .
```

Dla $K=LL^\dagger$ diagonalizujemy
$L^{-1}M_\sigma L^{-\dagger}=U\operatorname{diag}(\tau_j)U^\dagger$
i przyjmujemy $G=U^\dagger L^{-1}C$.

```{math}
:label: eddy-diagonal-resolvent
\Sigma_{\rm eddy}(\omega)
=G^\dagger \operatorname{diag}\left(
   \frac{\mathrm i\omega\tau_j}{1+\mathrm i\omega\tau_j}
  \right)G .
```

Forma ta zachowuje zero przy zerowej przewodności lub częstości
i unika odejmowania niemal równych odwrotności. Przy rzeczywistej
dodatniej częstości $\omega_r$ strata Joule'a daje
$\operatorname{Im}(\psi^\dagger\Sigma_{\rm eddy}(\omega_r)\psi)=
\omega_r a^\dagger M_\sigma a\ge0$. Przesunięcie własnej częstości
w konkretnym filmie zależy także od pól i profilu modu.

Dla jednego skalarnego modu na jednorodnym półnieskończonym porcie
profil wychodzący wynosi $\exp(-\mathrm iq s)$, gdzie $s$ rośnie na
zewnątrz domeny. Wkład energetyczny od pochodnej normalnej wynosi

```{math}
:label: radiation-port-dtn
\Sigma_{\rm port}(\omega)=\mathrm i q(\omega) W,\qquad
q(\omega)^2=\frac{(\omega-\omega_c)(\omega+\omega_c)}{v^2}.
```

Dla $\omega_r>\omega_c$ bierzemy $q>0$ i dostajemy dodatnie straty
radiacyjne. Dla $0\le \omega_r<\omega_c$ bierzemy
$q=-\mathrm i\sqrt{\omega_c^2-\omega_r^2}/v$, czyli pole malejące
z $s$ i rzeczywisty wkład energetyczny. Każdy wybór przedłużamy
analitycznie w swoim pasie częstości.

(symbols-and-si-units)=

| Symbol | Znaczenie | Jednostka SI |
| --- | --- | --- |
| $\omega$ | Częstość kątowa. | $\mathrm{rad\,s^{-1}}$ |
| $\omega_r$ | Częstość kątowa na osi rzeczywistej. | $\mathrm{rad\,s^{-1}}$ |
| $a$ | Krawędziowy potencjał wektorowy. | $\mathrm{Wb}$ |
| $\psi$ | Amplituda magnetyczna. | $1$ |
| $\Sigma_{\rm eddy}$ | Po odjęciu statyki energia własna prądów wirowych. | $\mathrm J$ |
| $K$ | Sztywność rotacji po usunięciu cechowania. | $\mathrm{J\,Wb^{-2}}$ |
| $M_\sigma$ | Macierz przewodności. | $\mathrm{J\,s\,Wb^{-2}}$ |
| $C$ | Sprzężenie potencjału z magnetyzacją. | $\mathrm{J\,Wb^{-1}}$ |
| $L$ | Czynnik Cholesky'ego sztywności. | $\mathrm{J^{1/2}\,Wb^{-1}}$ |
| $U$ | Unitarna baza znormalizowanej przewodności. | $1$ |
| $\tau_j$ | Czas relaksacji kanału przewodności. | $\mathrm s$ |
| $j$ | Indeks kanału przewodności. | $1$ |
| $G$ | Sprzężenie w bazie kanałów. | $\mathrm{J^{1/2}}$ |
| $\Sigma_{\rm port}$ | Energia własna portu. | $\mathrm J$ |
| $q$ | Osiowa liczba falowa portu. | $\mathrm{m^{-1}}$ |
| $W$ | Energetyczna waga portu. | $\mathrm{J\,m}$ |
| $\omega_c$ | Częstość odcięcia portu. | $\mathrm{rad\,s^{-1}}$ |
| $v$ | Prędkość w ośrodku zewnętrznym. | $\mathrm{m\,s^{-1}}$ |
| $s$ | Współrzędna skierowana na zewnątrz. | $\mathrm m$ |

(assumptions-and-validity)=

W modelu prądów wirowych pomijamy prąd przesunięcia. Bloki $K$,
$M_\sigma$ i $C$ odpowiadają tej samej dyskretyzacji. Dla portu
zakładamy rozdzielny profil, stałą prędkość i półnieskończony
ośrodek zewnętrzny. Cały prostokątny kontur, łącznie z jego wnętrzem,
pozostaje po jednej stronie odcięcia; próby pochodnej i korekty Newtona
muszą pozostać w tej samej dziedzinie analityczności.

(python-api)=

| Parametr | Typ | Domyślnie | SI | Walidacja | Znaczenie | Realizacja | IR |
| --- | --- | --- | --- | --- | --- | --- | --- |
| EddyCurrentSelfEnergy.curl_stiffness | ArrayLike | required | $\mathrm{J\,Wb^{-2}}$ | Skończona macierz hermitowska dodatnio określona. | Sztywność bez jądra cechowania. | Referencja CPU | Poza ProblemIR |
| EddyCurrentSelfEnergy.conductivity_mass | ArrayLike | required | $\mathrm{J\,s\,Wb^{-2}}$ | Skończona, hermitowska i półdodatnia; wymiary jak dla sztywności. | Straty przewodnika. | Referencja CPU | Poza ProblemIR |
| EddyCurrentSelfEnergy.magnetic_coupling | ArrayLike | required | $\mathrm{J\,Wb^{-1}}$ | Skończona macierz o zgodnej liczbie wierszy i co najmniej jednej kolumnie. | Wzajemne sprzężenie. | Referencja CPU | Poza ProblemIR |
| EddyCurrentSelfEnergy.evaluate.angular_frequency_rad_s | complex | required | $\mathrm{rad\,s^{-1}}$ | Skończona częstość poza biegunami dyfuzji. | Częstość dla ewaluacji. | Referencja CPU | Poza ProblemIR |
| RadiationPortSelfEnergy.weight_j_m | ArrayLike | required | $\mathrm{J\,m}$ | Skończona macierz hermitowska półdodatnia. | Energetyczna waga portu. | Referencja CPU | Poza ProblemIR |
| RadiationPortSelfEnergy.cutoff_rad_s | float | required | $\mathrm{rad\,s^{-1}}$ | Skończona i nieujemna. | Częstość odcięcia. | Referencja CPU | Poza ProblemIR |
| RadiationPortSelfEnergy.wave_speed_m_s | float | required | $\mathrm{m\,s^{-1}}$ | Skończona i dodatnia. | Prędkość fali. | Referencja CPU | Poza ProblemIR |
| RadiationPortSelfEnergy.reference_rad_s | float | required | $\mathrm{rad\,s^{-1}}$ | Skończona i dodatnia, różna od odcięcia. | Strona odcięcia. | Referencja CPU | Poza ProblemIR |
| RadiationPortSelfEnergy.evaluate.angular_frequency_rad_s | complex | required | $\mathrm{rad\,s^{-1}}$ | Skończona częstość po wybranej stronie odcięcia o nieujemnej części rzeczywistej. | Częstość dla ewaluacji. | Referencja CPU | Poza ProblemIR |

```python
# %% Wygaszanie przewodzącego kanału i propagującego portu
import numpy as np
from fullmag.analysis.dispersive_self_energies import EddyCurrentSelfEnergy, RadiationPortSelfEnergy

eddy = EddyCurrentSelfEnergy([[4.0]], [[2e-9]], [[0.2]])
port = RadiationPortSelfEnergy(
    weight_j_m=[[1e-8]], cutoff_rad_s=2e9, wave_speed_m_s=5000.0, reference_rad_s=4e9,
)
total = eddy.evaluate(4e9) + port.evaluate(4e9)
assert total.shape == (1, 1)
assert total[0, 0].imag > 0
assert np.array_equal(eddy.evaluate(0), [[0]])
```

(problem-ir)=

Referencyjne operatory przyjmują gotowe bloki Tier 4 poza ProblemIR.
Natywny etap FEM w tej gałęzi rozwiązuje skończoną płytę sprężystą.

(round-trip-and-failure-semantics)=

Requested intent określają dostarczone bloki i rzeczywista częstość
odniesienia portu. Resolved execution oznacza gęstą referencję CPU
w Pythonie. Validation errors są zgłaszane przed publikacją wyniku.
Unsupported combinations obejmują pozostałą swobodę cechowania,
niepasywne bloki i kontur przecinający odcięcie portu.

(discrete-realization)=

| Tor | Zakres |
| --- | --- |
| FEM CPU | Referencja algebraiczna dla dostarczonych bloków. Złożenie Nédéleca i portów wymaga natywnej realizacji. |
| FEM GPU | Złożenie i obliczenia portu lub prądów wirowych wymagają operatora GPU. |
| FDM CPU | Referencja wykorzystuje dostarczone macierze. Złożenie z siatki FDM wymaga adaptera. |
| FDM GPU | Wymaga osobnego operatora GPU. |

(implementation-mapping)=

EddyCurrentSelfEnergy przygotowuje rozkład sztywności i masy.
RadiationPortSelfEnergy wybiera przedłużenie gałęzi wychodzącej.
Obie metody dostarczają składnik macierzy wejściowej dla solvera NEP.

(validation)=

Testy obejmują bezpośrednią eliminację, bilans Joule'a i granicę
izolatora. Warunek portu porównujemy z propagacją i zanikiem w
jednym kanale oraz biegunem oscylatora bez odcięcia.

(limitations)=

Referencja wymaga małych macierzy, jawnego sprzężenia i oddzielnych
okien spektralnych dla różnych arkuszy propagacji. Solver nie dowodzi
kompletności widma; kwadratura i wymiar macierzy próbnej mogą pominąć korzenie.

(scientific-bibliography)=

- [Maksymov i Kostylev, Impact of eddy currents on the dispersion relation of surface spin waves in thin conducting magnetic films](https://doi.org/10.1088/0022-3727/46/49/495001).
- [Dirichlet-to-Neumann operator for diffraction problems in stratified anisotropic acoustic waveguides](https://doi.org/10.1016/j.crma.2015.12.018).

(source-code-index)=

| Plik | Symbol | Odpowiedzialność |
| --- | --- | --- |
| `packages/fullmag-py/src/fullmag/analysis/dispersive_self_energies.py` | `class EddyCurrentSelfEnergy` | Eliminacja pola elektromagnetycznego po odjęciu statyki. |
| `packages/fullmag-py/src/fullmag/analysis/dispersive_self_energies.py` | `class RadiationPortSelfEnergy` | Dyspersyjny warunek portu z wybraną gałęzią wychodzącą. |
| `packages/fullmag-py/tests/test_dispersive_self_energies.py` | `test_port_contour_newton_stays_on_analytic_side_of_cutoff` | Regresja różniczkowania portu po wybranej stronie odcięcia. |
