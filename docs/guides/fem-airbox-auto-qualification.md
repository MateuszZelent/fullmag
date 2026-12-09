# Sprawdzenie automatycznej siatki FEM

Uruchom odpowiedni skrypt w grupie Docker DEV tego checkoutu. Przypnij próbę i
hash konfiguracji do aktywnego receiptu grupy.

```bash
just docker-dev-script-pinned "$attempt" "$config_sha256" "$PWD" examples/airbox_auto_qualification/airbox_bilayer_cpu.py "$request_id"
```

Wykonaj każdą parę skryptów na CPU i GPU. Każdy skrypt rozwiązuje jeden krok
relaksacji w podwójnej precyzji i zapisuje wektor `H_demag`. Parametry obu
urządzeń są identyczne poza wyborem urządzenia i nazwą badania.

| Geometria | Przekroje |
|---|---|
| Dwie warstwy o rozmiarze 24 × 12 × 4 nm i szczelinie 4 nm | Pionowe odcinki dla x = −8, 0 i 8 nm przy y = 0,37 nm, przez obie warstwy i szczelinę |
| Dwie współosiowe powłoki o wysokości 8 nm, promieniach 8–12 i 16–20 nm i szczelinie radialnej 4 nm | Odcinki radialne przy 29°, 73° i 137° na wysokości z = 0,37 nm |

Przy odbiorze potwierdź użyte urządzenie w receipcie wykonanego etapu. Porównaj
granice w raporcie `automatic_mesh.extent` z obwiednią gotowej siatki. W każdym
przekroju policz co najmniej cztery komórki w szczelinie i trzy w każdej warstwie.
Zmierz długość najdłuższego odcinka w komórce i sprawdź zachowanie markerów.
Dopuszczalne odcinki na nominalnych przekrojach to 1 nm w szczelinie i 4/3 nm
w materiale. Osobno porównaj wektory pola na wspólnych punktach fizycznych.

Tolerancje pilota to 3 kA/m i 4%, a budżet potencjału wynosi 480 000 DOF.
Jednokrokowa próba sprawdza wykonanie i geometrię. Zbieżność pola wymaga dodatkowego
porównania z niezależnie zagęszczonym wzorcem.

[Kontrakt naukowy](../physics/fem-field-guided-meshing.md)
