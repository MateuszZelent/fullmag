# Plan implementacji: 3D Trim (z przekrojem wnętrza), Dynamic Camera Peel oraz naprawa dwuwarstw

**Specyfikacja źródłowa:** [2026-12-04-viewport-3d-trim-dynamic-camera-bilayer-fix-design.md](../specs/2026-12-04-viewport-3d-trim-dynamic-camera-bilayer-fix-design.md)  
**Gałąź:** `codex/viewport-3d-trim-bilayer-20261204`  
**Worktree:** `/home/kkingstoun/git/fullmag/worktrees/viewport-3d-trim-bilayer-20261204`

---

## Etap 1: Dokumentacja projektowa i aktualizacja specyfikacji modułu
- **Pliki:**
  - `docs/superpowers/specs/2026-12-04-viewport-3d-trim-dynamic-camera-bilayer-fix-design.md`
  - `docs/superpowers/plans/2026-12-04-viewport-3d-trim-dynamic-camera-bilayer-fix.md`
  - `docs/specs/frontend-v2/14-viewport-3d-module.md`
- **Weryfikacja:** przegląd linków i struktury markdown, commit 1.

---

## Etap 2: Naprawa przenikania tekstur w dwuwarstwach (TDD)

### Zadanie 2.1 — Precyzja zakresu głębokości kamery (`viewport3DCameraClip.ts`)
- **Test najpierw:** w `apps/control-room/src/modules/viewport-3d/layers/viewport3DCameraClip.test.ts` dodać testy:
  - szeroka, cienka dwuwarstwa (`1000 × 1000 × 2 nm`) z typowej odległości fit ma współczynnik `far / near < 50` (zamiast `~2000`),
  - kamera tuż przed sferą ograniczającą (`frontDepth = 1e-12 * R`) nie powoduje kolapsu `near` poniżej `referenceDepth / 1000`.
- **Implementacja:** zaktualizować `computeViewportCameraClipRange` przy zachowaniu przejścia wszystkich 6 istniejących testów.

### Zadanie 2.2 — Wyrównanie `polygonOffset` i maskowania tekstury (`TextureTransformGizmo.tsx`, `Viewport3DScene.tsx`)
- **Test najpierw:** w `apps/control-room/src/modules/viewport-3d/TextureTransformGizmo.test.tsx` dodać test potwierdzający `polygonOffsetFactor={1}` i `polygonOffsetUnits={1}` oraz test zgodności `resolveActiveAuthoredTextureSurfaceObjectIds` z `fdmSurfaceObjectIds`.
- **Implementacja:** wyrównać offsety w `TextureTransformGizmo.tsx` do `RENDER_POLICIES.solidSurface` (`1 / 1`) oraz przekazać `fdmSurfaceObjectIds` w `Viewport3DScene.tsx`.

### Zadanie 2.3 — `FrontSide` dla zamkniętych warstw i dwuprzejściowa przezroczystość (`FdmCuboidLayer.tsx`, `PrimitiveObjectLayer.tsx`)
- **Test najpierw:** testy jednostkowe w `FdmCuboidLayer.test.ts` i `PrimitiveObjectLayer.test.tsx` sprawdzające:
  - nieprzezroczysta, nieprzycięta zamknięta bryła używa `FrontSide`,
  - przy aktywnym przekroju/trim/peel lub `imported-surface` używa `DoubleSide`,
  - przy `opacity < 1` renderowane są dwa przejścia (`BackSide` `renderOrder=10` + `FrontSide` `renderOrder=11`).
- **Implementacja:** zaktualizować logikę `side` oraz dodać drugie przejście `FrontSide` w trybie półprzezroczystym w obu warstwach.

### Zadanie 2.4 — Eliminacja podwójnego rysowania nakładających się widoków FDM `object` / `region`
- **Test najpierw:** testy dla helpera `partitionRenderedFdmTargetViews` (w `viewport3DFdmTargetViews.test.ts`), weryfikujące brak współdzielenia tego samego `instanceOrdinal` między renderowanym widokiem obiektu i regionu.
- **Implementacja:** dodać `partitionRenderedFdmTargetViews` i użyć go przy budowaniu listy renderowanych warstw w `useViewport3DSceneModel.ts` / `Viewport3DScene.tsx`.

### Zadanie 2.5 — Spójna orientacja zewnętrzna wyprowadzonych ścianek FEM (`viewport3dTopologyIndexModel.ts`)
- **Test najpierw:** test w `viewport3dTopologyIndexModel.test.ts` dla dwóch sąsiednich czworościanów/sześcianów w dwuwarstwie sprawdzający orientację wszystkich wyprowadzonych ścianek brzegowych na zewnątrz elementu.
- **Implementacja:** orientacja trójkątów/czworokątów w `derivedPartBoundaryFaces` za pomocą iloczynu wektorowego względem centroidu elementu właściciela + użycie `FrontSide` dla zamkniętych, nieprzezroczystych i nieprzyciętych części w `MeshPartLayer.tsx`.

- **Weryfikacja Etapu 2:** uruchomienie wszystkich testów `viewport-3d` i commit 2.

---

## Etap 3: Silnik 3D Trim, wewnętrzne przekroje (Caps) i Dynamic Camera Peel (TDD)

### Zadanie 3.1 — Czysty model matematyczny (`viewport3dTrimModel.ts` + `.test.ts`)
- Presety (`half-x`, `half-y`, `half-z`, `quarter`, `octant`, `slab-z`), wyznaczanie normalnej i stałej płaszczyzny z `axis / position / invert / azimuthDeg / elevationDeg`, rozwiązywanie granic celu (`scene` vs `selected`), oraz wyliczanie parametrów `uFmPeelNear` i `uFmPeelFar` z pozycji i kierunku kamery (skalowo-niezmiennicze dla SI).

### Zadanie 3.2 — Stan w `viewport3dStore.ts` (+ `.test.ts`)
- Dodanie pól `trim` i `dynamicCameraPeel` oraz akcji `setTrim`, `applyTrimPreset`, `resetTrim`, `setDynamicCameraPeel`, `resetDynamicCameraPeel` z bezpiecznym resetem przy `resetWidgetState`.

### Zadanie 3.3 — Wspólny rejestr uniformów i shader patcher (`viewport3dTrimShader.ts` + `.test.ts`)
- Imperatywny rejestr uniformów GLSL i patcher `applyViewport3DTrimShaderPatch` (ze stabilnym `customProgramCacheKey`), wspierający:
  - cięcie `plane`, `box`, `corner` (oktant),
  - `Dynamic Camera Peel` (`depth-plane`, `radial-sphere`, `alpha`, `dither`, opcjonalny `rim`).
- Integracja w `viewport3dScalarSurfaceShader.ts`, `viewport3dFieldPresentationMaterial.ts`, `MeshPartLayer.tsx`, `FdmCuboidLayer.tsx`, `PrimitiveObjectLayer.tsx`, `TextureTransformGizmo.tsx` i `VectorFieldLayer.tsx`.

### Zadanie 3.4 — Generator przekrojów wnętrza (`layers/viewport3dVolumeCutCap.ts` + `.test.ts`)
- Analityczne budowanie gęstej siatki przekroju dla prymitywów (`sphere`, `cylinder`, `box`, `microstrip`, `cpw`, CSG) dla trybów `plane`, `box` i 3-ściennego `corner` (oktantu) wraz z próbkowaniem 3D kolorów tekstury magnetycznej przez `sampleSurfaceColors`.
- Przecinanie siatek objętościowych FEM (`tet4`, `prism6`, `pyramid5`, `hex8`) z liniową interpolacją aktywnego pola wzdłuż krawędzi i limitem budżetu wierzchołków.
- Odsłanianie wewnętrznych komórek FDM na płaszczyźnie cięcia w `FdmCuboidLayer`.

### Zadanie 3.5 — Warstwa `layers/TrimCutawayLayer.tsx` (+ `.test.tsx`) i podpięcie do `Viewport3DScene.tsx`
- Aktualizacja uniformów Trim/Peel w `useFrame` wyłącznie przy zmianie kamery lub stanu trim/peel (0 redrawów w bezruchu).
- Renderowanie wewnętrznych przekrojów (Caps) dla prymitywów (z teksturą magnetyczną lub kolorem CAD) oraz siatek FEM (z aktywnym shaderem pola).
- Opcjonalna prowadnica cięcia (`showGuide`) z uchwytem drag (`onMoveGestureActiveChange`).
- Pełna rejestracja i zwalnianie zasobów WebGL przez `tracker`.

- **Weryfikacja Etapu 3:** wszystkie testy `viewport-3d`, typecheck i commit 3.

---

## Etap 4: Interfejs użytkownika 3D Trim i Dynamic Camera Peel (TDD)

### Zadanie 4.1 — Popover `components/Viewport3DTrimPopover.tsx` (+ `.test.tsx`) i style CSS
- Szklany popover zgodny z tokenami `--fm-*` (Light/Dark), kontenerowymi zapytaniami `@container`, pełną obsługą klawiatury i komunikatami `role="status"`.
- Presety, tryby, zakres (`Whole scene` / `Selected object`), suwaki cięcia, przełączniki `Interior cap` i `Cut guide`, oraz sekcja `Dynamic Camera Peel`.

### Zadanie 4.2 — Integracja w `Viewport3DToolbar.tsx`, `Viewport3DSettingsContent.tsx` i `manifest.ts`
- Przycisk `Trim` w grupie `Inspection` paska narzędzi (z roving focus) oraz szybki przełącznik `Dynamic proximity peel` w menu `Camera`.
- Dwie sekcje ustawień w zakładce `View` (`3D Trim & Cutaway`, `Dynamic Camera Peel`).
- Rejestracja komend w `manifest.ts` oraz testy `Viewport3DToolbar.test.tsx`, `Viewport3DSettingsContent.test.tsx`, `manifest.test.ts`.

- **Weryfikacja Etapu 4:** testy UI, lint, typecheck i commit 4.

---

## Etap 5: Pełna weryfikacja, Browser WebGL QA, przegląd kodu, PR i merge
1. Bramki źródłowe:
   - `pnpm --dir apps/control-room lint`
   - `pnpm --dir apps/control-room typecheck`
   - `pnpm --dir apps/control-room check:architecture-hygiene`
   - `pnpm --dir apps/control-room check:api-hygiene`
   - `pnpm --dir apps/control-room check:design`
   - `pnpm --dir apps/control-room exec vitest run src/modules/viewport-3d/`
2. **Browser WebGL QA (Playwright / Chromium)** w naszym izolowanym środowisku DEV:
   - weryfikacja kuli 3D z teksturą magnetyczną przeciętej w `Half` i `Octant`,
   - weryfikacja `Dynamic Camera Peel` przy zbliżaniu kamery,
   - weryfikacja dwuwarstwy (brak przenikania tekstur / Z-fightingu),
   - weryfikacja motywów Light i Dark, wąskiego viewportu oraz 0 redrawów w bezruchu i braku `contextLost`.
3. Niezależny przegląd kodu (`code-reviewer`) i naniesienie ewentualnych poprawek.
4. Push gałęzi, otwarcie PR na `master`, weryfikacja CI, merge PR, fast-forward głównego checkoutu `master`, zamknięcie naszego kontenera DEV, `worktree-finish`, usunięcie worktree i lokalnej gałęzi.
