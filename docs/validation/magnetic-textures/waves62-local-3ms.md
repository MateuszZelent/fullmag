# Lokalny test 3MS dla waves62

Raport [waves62-local-3ms.json](waves62-local-3ms.json) powstał z zapisanych
archiwów W0, W1, W2 i W4. Skrypt sprawdza ich skróty względem raportu serii,
geometrię, maskę, jednostki i wspólny zegar. Analizuje 800 próbek co 1 ps.
Końcową próbkę na 800 ps pomija, aby zachować 50 okresów nośnej w DFT.
Wybrana stała komórka laboratoryjna ma współrzędne (−2, +2) nm.
Próbka `H_drive_x` w antenie daje 62,5 GHz. W W1 i W4 jej różnica wynosi 0 A/m.
Nie jest to pomiar pełnego rozkładu napędu.

W oknie 128 próbek, przy nakładaniu 50% i 32 realizacjach kontroli fazowej
otrzymano dla W4 pik 7,8125 + 23,4375 → 31,25 GHz z b² ≈ 0,9573.
W W2 bez fali występuje niemal identyczny pik z b² ≈ 0,9568.
Po odjęciu W2 oraz w różnicy W4−W2−W1+W0 estymator nie zwrócił
kandydatów przy tych ustawieniach. Nie dowodzi to braku sprzężenia w całym
falowodzie. Różnice obejmują również dynamikę własną tekstury i odpowiedź
nieliniową. Jeden punkt laboratoryjny nie śledzi rdzenia.

Nie sprawdzono przestrzennych kształtów modów ani symetrii Hamiltonianu.
Wszystkie kanały mają zero potwierdzeń 3MS. Duża bikoherencja W2 pokazuje,
dlaczego sama wartość piku nie wystarcza do przypisania mechanizmu.
Kontrola 32 surogatami ma ograniczoną rozdzielczość statystyczną.

Odtworzenie z katalogu repozytorium po udostępnieniu tych samych archiwów

```bash
OPENBLAS_NUM_THREADS=1 OMP_NUM_THREADS=1 PYTHONDONTWRITEBYTECODE=1 \
PYTHONPATH=packages/fullmag-py/src /usr/bin/python3 -B \
  scripts/analysis/measure_magnetic_local_3ms_screen.py \
  --root examples/magnetic_textures/qualification/stable/waves62 \
  --output /tmp/waves62-local-3ms-reproduced.json
```

Skrypt wymaga nowej ścieżki wyjściowej i odmawia pracy po zmianie skrótu
archiwum. Raport serii i dane solvera muszą odpowiadać tym samym źródłom.
