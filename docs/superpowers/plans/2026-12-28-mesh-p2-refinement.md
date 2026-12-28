# Plan wdrożenia wbudowanej siatki Ni-28

> Wykonanie przez superpowers:subagent-driven-development z odrębnymi testami kontraktu, CAD i dzielenia elementów.

**Cel** obejmuje samodzielny publiczny skrypt od CAD do RF przy zadanym poziomie N0–N3.

**Architektura** zachowuje jeden generator wspólnej domeny, konfigurację powietrza w Universe, reguły na obiekcie oraz istniejące MeshData i ProblemIR. Implementacja w Pythonie wewnątrz Fullmaga używa OCC/Gmsh, NumPy i SciPy. Solver wykonuje dotychczasowe etapy na FEM CPU.

## 1. Definicje i wejście

- [x] Opisać wzór, granice i progi w nocie 0100 przed zmianą numeryki.
- [x] W `packages/fullmag-py/tests` dodać testy odmowy, serializacji dwóch operacji i eksportu dla odrębnych nazw. Uruchomić przez unittest, potwierdzić brak metod.
- [x] W `world.py` i `meshing/_curved_operations.py` zdefiniować `body.mesh.woodpile_shell(...)` i `body.mesh.refine_region(...)`. W `runtime/script_builder` obsłużyć oba kierunki i odświeżyć schemat DSL. Sprawdzić testy kontraktu.

## 2. Siatka domeny

- [x] Zbudować testy małej powłoki i odwróconego P2. W `meshing/_gmsh_woodpile_shell.py` korzystać z ustawień obiektu oraz powietrza i z wymaganej geometrii. Użyć kontrolowanej korekty z ochroną granicy zewnętrznej i certyfikacji P2 Fullmaga.
- [x] Dodać test wspólnej krawędzi Ni–powietrze. W `meshing/_quadratic_refinement.py` podzielić wszystkie przylegające czworościany, przeliczyć mapę i znaczniki. Zmierzyć stałość objętości i mapy przy podziale, odrzucić puste selekcje oraz budżet bez pokrycia.
- [x] W `meshing/asset_pipeline.py` zrealizować dozwolone operacje raz, sprawdzić raport i klucze cache. Utrzymać odmowy dla pozostałych operacji. Po testach zapisać zweryfikowane etapy na gałęzi zadania.

## 3. Dowód użytkowy

- [x] Dodać jeden skrypt do `examples` z poziomem 0–3, punkt r3 jak w projekcie. Zweryfikować pełne przechwytywanie i eksport, zwykły Build, ponowną budowę i wynik na 56 końcach. Przekroczenie budżetu lub niepoprawne elementy kończą test bez podmiany ustawień.
- [ ] Porównać wierzchołki i komórki z referencjami. Pod kontrolą RAM sprawdzić Solve poprzez zarządzany backend i ocenić 28 faz, 20 przyrostów oraz obie całki. C z MPH raportować osobno. Zweryfikować przykłady, dokumentację, testy regresji oraz zmiany PR i integrację zgodnie z AGENTS.md.
