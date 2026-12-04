# Projekt: 3D Trim (przekroje z teksturą wnętrza), dynamiczne obieranie kamerą oraz naprawa przenikania tekstur w dwuwarstwach

**Data:** 2026-12-04  
**Zakres:** `apps/control-room/src/modules/viewport-3d/` oraz powiązane style design systemu (`apps/control-room/src/design/styles/`).  
**Status:** Zatwierdzony do realizacji end-to-end (frontend-only, bez zmian w solverach Rust/CUDA ani w kontrakcie HTTP/OpenAPI).

---

## 1. Cel i wymagania użytkownika

1. **3D Trim / Cutaway dla Viewportu 3D**:
   - Możliwość precyzyjnego przekrojenia sceny lub zaznaczonego obiektu (np. kuli 3D na pół, w ćwiartce, w oktancie albo pudełkiem / przekrojem równoległym) z **widocznym wnętrzem** — w szczególności z **wewnętrzną teksturą magnetyczną lub polem fizycznym** na płaszczyznach cięcia, zamiast pustej wydrążonej skorupy.
   - Obsługa presetów (`Half X`, `Half Y`, `Half Z`, `Quarter`, `Octant`, `Slab`), dowolnego kąta nachylenia płaszczyzny (azymut + elewacja), odwracania strony cięcia (`Flip`), zakresu cięcia (`Whole scene` vs `Selected object`), a także opcjonalnej interaktywnej prowadnicy cięcia w 3D.
2. **Dynamiczna kamera ze strefowym wygaszaniem zbliżeniowym (Dynamic Camera Proximity Peel)**:
   - Gdy kamera zbliża się do obiektu lub zagłębia w strukturę wielowarstwową, najbliższe kamerze warstwy płynnie zanikają z gładkim gradientem przezroczystości (lub trybem ditheringu zachowującym dokładny bufor głębokości), odsłaniając wnętrze bez ręcznego przesuwania płaszczyzny cięcia.
   - Tryb niezależny lub łączony z 3D Trim, działający skalowo-niezmienniczo w jednostkach SI (zarówno dla nanoskali `1e-9 m`, jak i mikro/milimetrów), z automatycznym dostosowaniem dystansu do rozmiaru celu/sceny lub ręcznym strojeniem (`Peel depth`, `Fade softness`, kształt `View plane` vs `Radial lens`, styl `Smooth fade` vs `Exact-depth dither`).
3. **Naprawa błędu „przenikania się tekstur” w dwuwarstwach (bilayer Z-fighting / bleed-through)**:
   - Wyeliminowanie migotania, mieszania i przebijania dolnej warstwy przez górną w wizualizacji 3D dwuwarstw i struktur wielowarstwowych (zarówno FDM, prymitywów z teksturowaniem `TextureTransformGizmo`, jak i współdzielonych siatek FEM).

---

## 2. Analiza przyczyn źródłowych przenikania tekstur w dwuwarstwach

Weryfikacja kodu źródłowego `apps/control-room/src/modules/viewport-3d/` ujawniła **pięć nakładających się przyczyn źródłowych**:

### 2.1. Załamanie precyzji bufora głębokości w `viewport3DCameraClip.ts`
- `computeViewportCameraClipRange` (`layers/viewport3DCameraClip.ts:33-40`) wylicza:
  `near = Math.max(Number.MIN_VALUE, Math.min(referenceDepth / 1_000, frontDepth > 0 ? frontDepth / 2 : Infinity))`.
- Skutek 1 (z zewnątrz sfery ograniczającej): przy typowym kadrze fit (`depth ≈ 3R`, `frontDepth ≈ 2R`) parametr `near` jest sztucznie obniżany do `referenceDepth / 1000 = 0.003R` zamiast `~0.25–0.5 * frontDepth`. Marnuje to ~100–200× precyzji 24-bitowego bufora Z na szerokich, cienkich dwuwarstwach (np. `1000 × 1000 × 2 nm`).
- Skutek 2 (przejście przez promień sfery ograniczającej): gdy `0 < frontDepth << referenceDepth / 1000`, `frontDepth / 2` spada ku `1e-15`, podczas gdy `far = depth + 4R`. Stosunek `far / near` rośnie do `10^8–10^12`, co całkowicie degraduje bufor Z.
- **Rozwiązanie**:
  - Dla `frontDepth > referenceDepth / 100`: `near = Math.min(frontDepth * 0.5, Math.max(referenceDepth / 1_000, frontDepth * 0.25))` — zachowuje pełną widoczność obiektu i zwiększa precyzję Z o dwa rzędy wielkości.
  - Dla `referenceDepth / 100_000 <= frontDepth <= referenceDepth / 100`: `near = Math.min(referenceDepth / 1_000, frontDepth / 2)` — zachowuje zgodność z mikroskopijnymi przypadkami brzegowymi (np. blisko płaszczyzny obiektu).
  - Dla `frontDepth < referenceDepth / 100_000`: traktowanie jak wnętrze sfery (`near = referenceDepth / 1_000`), eliminujące kolaps `near → 1e-15`.

### 2.2. Niespójny `polygonOffset` między `TextureTransformGizmo.tsx` a `RENDER_POLICIES.solidSurface`
- `RENDER_POLICIES.solidSurface` (`layers/viewport3DRenderPolicy.ts:48-50`) ustawia `polygonOffsetFactor: 1, polygonOffsetUnits: 1`.
- `TextureTransformGizmo.tsx` (linie 3373–3374 oraz 3514–3515) ustawia `polygonOffsetFactor: 0.5, polygonOffsetUnits: 0.5`.
- Przy kątach ukośnych na cienkich dwuwarstwach nachyleniowy `glPolygonOffset` przesuwa głębię proporcjonalnie do `factor`. Dolna warstwa z `factor = 0.5` dostaje o połowę mniejsze odsunięcie niż górna warstwa z `factor = 1.0`, przez co dolna warstwa wygrywa test głębokości i przebija przez górną.
- Dodatkowo `Viewport3DScene.tsx` przy wywołaniu `resolveActiveAuthoredTextureSurfaceObjectIds` nie przekazuje `fdmSurfaceObjectIds`, co powoduje niezgodność ukrywania bazowej powierzchni z `Viewport3DTextureTransformLayer`.
- **Rozwiązanie**: Wyrównanie `polygonOffsetFactor={1}` i `polygonOffsetUnits={1}` w `TextureTransformGizmo.tsx` oraz przekazanie `fdmSurfaceObjectIds` do `resolveActiveAuthoredTextureSurfaceObjectIds`.

### 2.3. Walka koplanarnych ścianek na styku warstw (`DoubleSide`) oraz brak przejścia `FrontSide` w trybie półprzezroczystym
- `FdmCuboidLayer.tsx` renderuje zamknięte sześciany `BoxGeometry(1, 1, 1)` (z `voxelFillRatio = 1`) z `side: DoubleSide`. Na granicy dwuwarstwy górna ścianka dolnej warstwy (`z = z0`) i dolna ścianka górnej warstwy (`z = z0`) są dokładnie koplanarne — przy `DoubleSide` obie są rasteryzowane i walczą o ten sam piksel.
- Analogicznie `PrimitiveObjectLayer.tsx` używa `DoubleSide` dla zamkniętych brył (`box`, `sphere`, `cylinder`, `microstrip`, `cpw`, CSG).
- Ponadto zarówno `FdmCuboidLayer.tsx`, jak i `PrimitiveObjectLayer.tsx` przy `opacity < 1` renderują wyłącznie przejście `contextSurface` (`BackSide`), pomijając drugie przejście `contextSurfaceFront` (`FrontSide`), przez co półprzezroczyste warstwy znikają z frontu i mieszają kolejność.
- **Rozwiązanie**: Dla zamkniętych brył z orientacją na zewnątrz używać `FrontSide`, gdy obiekt jest nieprzezroczysty i nie jest aktualnie rozcięty przez clip/trim/peel (automatycznie przełączać na `DoubleSide`, gdy aktywny jest clip, trim, dynamic peel lub dla otwartego `imported-surface`). W trybie półprzezroczystym (`opacity < 1`) renderować parę przejść `BackSide` (`renderOrder: 10`) + `FrontSide` (`renderOrder: 11`), spójnie z `MeshPartLayer`.

### 2.4. Podwójne renderowanie nakładających się warstw FDM `object` i `region`
- `buildViewport3DFdmTargetViews` (`model/viewport3DFdmTargetViews.ts:285-288`) przypisuje komórki należące do regionu zarówno do widoku `object:<id>`, jak i `region:<id>`.
- `useViewport3DSceneModel.ts` i `Viewport3DScene.tsx` renderują następnie osobny `<FdmCuboidLayer>` dla obu widoków dokładnie w tych samych współrzędnych 3D — generując 100% koplanarnego Z-fightingu w każdej dwuwarstwie zbudowanej z regionów!
- **Rozwiązanie**: Zachować semantykę `buildViewport3DFdmTargetViews` dla inspektora/testów, a w warstwie budowania renderowanych widoków FDM (`partitionRenderedFdmTargetViews`) wyodrębniać osobny renderowany widok regionu tylko wtedy, gdy jego efektywna widoczność lub styl różni się od właściciela `object:<id>` — oraz odejmować przypisane mu `instanceOrdinals` od widoku właściciela, aby żadna komórka nie była rysowana podwójnie.

### 2.5. Współdzielone ściany interfejsowe FEM bez spójnej orientacji zewnętrznej
- W `viewport3dTopologyIndexModel.ts` (`derivedPartBoundaryFaces`), gdy `part.boundary_face_indices` jest puste, wyznaczane są wszystkie ściany brzegowe danej części — w tym współdzielony `material_interface` dla obu sąsiednich warstw, z dowolną orientacją normalnej.
- **Rozwiązanie**: Orientować wyprowadzone ściany brzegowe konsekwentnie na zewnątrz względem centroidu elementu właściciela (na bazie `topology.positions`) i w przypadku zamkniętych, nieprzezroczystych sąsiednich części FEM korzystać z `FrontSide` (przełączanego na `DoubleSide` wyłącznie przy otwartym przekroju/peelu), dzięki czemu tylna ściana warstwy dolnej na interfejsie jest odrzucana przez back-face culling i nigdy nie walczy z górną warstwą.

> **Dlaczego NIE włączamy `logarithmicDepthBuffer: true`?**  
> Warstwa postprocessingu `N8AO` oraz niestandardowy shader `viewport3dScalarSurfaceShader.ts` wymagają standardowego bufora głębokości i nie wspierają logarytmicznych fragmentów głębokości. Pięć powyższych poprawek usuwa przyczyny źródłowe przy zachowaniu Early-Z oraz kompatybilności z N8AO i trybami Scientific/Presentation.

---

## 3. Architektura 3D Trim, wewnętrznych przekrojów (Caps) i Dynamic Camera Peel

### 3.1. Model stanu i własność danych (`viewport3dTrimModel.ts`, `viewport3dStore.ts`)
Stan Trim i Dynamic Camera Peel jest lokalnym stanem widżetu viewportu (w `viewport3dStore.ts`, kategoria *Widget State* wg `frontend-v2-state-hygiene`): nie mutuje danych fizycznych, nie wywołuje ponownego pobierania pól ani przebudowy topologii.

```ts
export type Viewport3DTrimMode = 'off' | 'plane' | 'box' | 'corner';
export type Viewport3DTrimScope = 'scene' | 'selected';
export type Viewport3DTrimAxis = 'x' | 'y' | 'z';
export type Viewport3DTrimPreset = 'half-x' | 'half-y' | 'half-z' | 'quarter' | 'octant' | 'slab-z';

export interface Viewport3DTrimState {
  mode: Viewport3DTrimMode;
  scope: Viewport3DTrimScope;
  axis: Viewport3DTrimAxis;
  /** Pozycja płaszczyzny cięcia w zakresie [0, 1] względem bounds celu/sceny. */
  position: number;
  /** Odwrócenie utrzymywanej półprzestrzeni. */
  invert: boolean;
  /** Kąt azymutalny nachylenia płaszczyzny w stopniach [-180, 180]. */
  azimuthDeg: number;
  /** Kąt elewacji nachylenia płaszczyzny w stopniach [-90, 90]. */
  elevationDeg: number;
  /** Znormalizowane granice [0, 1] dla trybu box (wycinek prostopadłościenny). */
  boxMin: [number, number, number];
  boxMax: [number, number, number];
  /** Punkt narożny [0, 1]^3 oraz znaki usuwanego oktantu (+1 / -1) w trybie corner. */
  cornerOrigin: [number, number, number];
  cornerSign: [1 | -1, 1 | -1, 1 | -1];
  /** Czy rysować pełny przekrój wnętrza (tekstura / pole / bryła). */
  showCap: boolean;
  /** Czy rysować subtelną ramkę/prowadnicę płaszczyzny cięcia. */
  showGuide: boolean;
}

export type Viewport3DDynamicPeelMode = 'depth-plane' | 'radial-sphere';
export type Viewport3DDynamicPeelStyle = 'alpha' | 'dither';

export interface Viewport3DDynamicCameraPeelState {
  enabled: boolean;
  scope: Viewport3DTrimScope;
  mode: Viewport3DDynamicPeelMode;
  style: Viewport3DDynamicPeelStyle;
  /**
   * Znormalizowany zasięg obierania [0, 1] (udział promienia celu/sceny):
   * określa, jak głęboko przed kamerą warstwy zaczynają być wycinane/wygaszane.
   */
  depthFraction: number;
  /**
   * Szerokość strefy przejścia gradientu przezroczystości [0.05, 1]
   * jako ułamek promienia celu/sceny.
   */
  softnessFraction: number;
  /** Czy wzmacniać subtelną krawędź przejścia (rim cue) w strefie obierania. */
  highlightRim: boolean;
}
```

### 3.2. Wspólny rejestr uniformów i shader patcher (`viewport3dTrimShader.ts`)
- Zamiast przebudowywać geometrię lub wywoływać re-render Reacta przy ruchu kamery, utrzymujemy obiekt imperatywnych uniformów WebGL (`Viewport3DTrimUniforms`), aktualizowany wyłącznie w `useFrame` przy wykryciu zmiany pozycji/kierunku kamery lub konfiguracji trim/peel (**zero redrawów w bezruchu**).
- Dlaczego shader zamiast samych `gl.clippingPlanes`?
  1. Wbudowane `clippingPlanes` Three.js realizują wyłącznie koniunkcję półprzestrzeni (przecięcie), więc nie potrafią wyciąć **oktantu / ćwiartki** (`s_x(p_x - c_x) > 0 && s_y(p_y - c_y) > 0 && s_z(p_z - c_z) > 0` — operacja różnicy zbiorów).
  2. `clippingPlanes` nie obsługują gładkiego gradientu przezroczystości zależnego od odległości od kamery (`Dynamic Camera Proximity Peel`).
  3. Ujednolicenie logiki w shaderze pozwala stosować dokładnie ten sam zakres (`scene` vs `selected` objectId) w:
     - `viewport3dScalarSurfaceShader.ts` (tryb Scientific),
     - `viewport3dFieldPresentationMaterial.ts` (tryb Presentation PBR),
     - materiałach standardowych i bazowych w `MeshPartLayer`, `FdmCuboidLayer`, `PrimitiveObjectLayer`, `TextureTransformGizmo`, `VectorFieldLayer` (poprzez `applyViewport3DTrimShaderPatch` ze stabilnym `customProgramCacheKey`).
- **Matematyka Dynamic Camera Proximity Peel w GLSL**:
  - Dla fragmentu w przestrzeni świata `vFmTrimWorldPos`:
    - Tryb `depth-plane`: `d = dot(vFmTrimWorldPos - uFmPeelCamPos, uFmPeelCamForward)` (odległość wzdłuż osi wzroku kamery).
    - Tryb `radial-sphere`: `d = distance(vFmTrimWorldPos, uFmPeelCamPos)` (sferyczna soczewka wokół kamery).
  - `peelFactor = smoothstep(uFmPeelNear, uFmPeelFar, d)`:
    - `d <= uFmPeelNear` → `discard` (najbliższe warstwy całkowicie znikają).
    - `uFmPeelNear < d < uFmPeelFar`:
      - Styl `alpha`: `diffuseColor.a *= peelFactor;` plus opcjonalny subtelny akcent krawędzi przekroju (`rim = 4.0 * peelFactor * (1.0 - peelFactor)`).
      - Styl `dither`: porównanie `peelFactor` z Interleaved Gradient Noise (`IGN(gl_FragCoord.xy)`) — deterministyczny, wolny od wzorów mory i bez artefaktów kolejności alpha, z pełnym zapisem do bufora Z.
  - Zakres `uFmPeelNear` i `uFmPeelFar` automatycznie reaguje na odległość kamery od środka celu `distToTarget` oraz jego promień `R`:
    - Gdy kamera jest daleko od obiektu (`distToTarget > R + peelDepth + fadeWidth`), `uFmPeelFar` leży przed przednią ścianą obiektu → obiekt pozostaje w 100% niezmieniony.
    - W miarę zbliżania kamery do obiektu płaszczyzna/sfera peel wnika w bryłę, odsłaniając kolejno jej zewnętrzne i wewnętrzne warstwy z płynnym gradientem.
  - **Ochrona wierności naukowej (Scientific mode)**: gdy `peelFactor >= 0.999`, kolor w trybie Scientific pozostaje nietknięty (0% zmiany piksela); akcent krawędzi (`highlightRim`) może pojawić się wyłącznie w strefie przejścia (`0 < peelFactor < 1`), a użytkownik może go wyłączyć.

### 3.3. Silnik przekrojów wnętrza z teksturą i polem (`layers/viewport3dVolumeCutCap.ts` + `TrimCutawayLayer.tsx`)
Kluczowa zaleta ponad zwykły `ClipPlaneLayer`: po rozcięciu obiektu (np. kuli z teksturą magnetyczną albo siatki FEM/FDM) użytkownik widzi **wypełniony przekrój wnętrza**:

1. **Prymitywy geometryczne (`sphere`, `cylinder`, `box`, `microstrip`, `cpw`, CSG)**:
   - Dla każdej aktywnej płaszczyzny cięcia (1 płaszczyzna dla `plane`, do 6 dla `box`, 3 prostopadłe płaszczyzny dla `corner`/`octant`) obliczana jest w przestrzeni lokalnej prymitywu dokładna siatka przekroju:
     - **Kula (`sphere`)**: analityczny dysk kołowy o promieniu $\sqrt{R^2 - h^2}$ i regularnej siatce pierścieniowo-promieniowej (gęste próbkowanie dla płynnej tekstury magnetycznej na przekroju!).
     - **Walec (`cylinder`)**: analityczny przekrój płaszczyzną (koło, elipsa lub prostokąt obcięty płaszczyznami podstaw) z zagęszczoną siatką wierzchołków.
     - **Prostopadłościan (`box`)**: wielokąt przecięcia prostopadłościanu z płaszczyzną (algorytm cięcia krawędzi + sortowanie kątowe + podział siatkowy do gładkiej interpolacji kolorów tekstury).
     - Dla trybów `box` i `corner` trójkąty przekroju są dodatkowo przycinane do granic wycinanego obszaru (np. ćwiartka dysku na każdej z trzech ścian oktantu kuli!).
   - **Kolorowanie przekroju prymitywu**:
     - Jeśli prymityw posiada aktywną **autorską teksturę magnetyczną** (w `textureTransformModel`), wierzchołki siatki przekroju są próbkowane bezpośrednio przez `sampleSurfaceColors` w ich rzeczywistych współrzędnych 3D `(x, y, z)` wewnątrz bryły — dając dokładny 3D przekrój wiru, skyrmionu, domeny, hopfionu czy tekstury analitycznej w środku kuli!
     - Jeśli prymityw nie ma tekstury, przekrój otrzymuje lekko przyciemniony/kontrastowy materiał bazowy obiektu (styl przekroju CAD).
2. **Siatki objętościowe FEM (`DecodedTopology` + `DecodedFieldVector`)**:
   - Moduł `sliceFemVolumeByPlane` przecina elementy objętościowe (`tet4`, `prism6`, `pyramid5`, `hex8` dekomponowane deterministycznie na czworościany) aktywnymi płaszczyznami cięcia.
   - Wzdłuż każdej przeciętej krawędzi liniowo interpolowane są współrzędne węzłów oraz wartości aktywnego pola (`scalar`, `vector` lub składowa zespolona).
   - Wynikowa geometria jest renderowana przez istniejący `createScalarSurfaceShaderMaterial` (Scientific) lub `Viewport3DFieldPresentationMaterial` (Presentation), zachowując dokładnie tę samą paletę barw, zakres i legendę!
   - Budżet wierzchołków jest jawnie ograniczony, a przy `mode === 'off'` lub `showCap === false` nie są wykonywane żadne alokacje.
3. **Siatki FDM (dwuwarstwy i objętości wokselowe)**:
   - W trybie `geometryScope === "surface"` standardowo budowane są wyłącznie komórki brzegowe. Gdy dla celu FDM aktywny jest `trim` z `showCap === true` (lub `dynamicCameraPeel.enabled`), builder w `FdmCuboidLayer` uwzględnia również komórki wewnętrzne przylegające do płaszczyzny cięcia (albo pełny podzbiór widocznych komórek dla aktywnego przekroju), dzięki czemu wnętrze dwuwarstwy i brył FDM ujawnia rzeczywiste komórki z kolorami pola!
4. **Interaktywna prowadnica cięcia (`showGuide`)**:
   - Półprzezroczysta ramka płaszczyzny cięcia ze znacznikiem uchwytu; przeciąganie uchwytu aktualizuje `trim.position` z pauzowaniem `OrbitControls` przez `onMoveGestureActiveChange`.
   - Wszystkie geometrie i materiały w `TrimCutawayLayer` są rejestrowane i zwalniane przez `tracker` (`frontend-v2-viewport-lifecycle`).

---

## 4. Interfejs użytkownika (UI/UX) i zgodność z Modern Web Guidance

1. **Pasek narzędzi `Viewport3DToolbar.tsx` (grupa `Inspection`)**:
   - Nowy przycisk `Trim` (z ikoną `Scissors` / przekroju, wskaźnikiem aktywności gdy `trim.mode !== 'off'` lub `dynamicCameraPeel.enabled`, `aria-pressed`, `aria-expanded`, `aria-haspopup="dialog"`), zintegrowany z istniejącą nawigacją klawiszową roving tabindex (`toolbar` pattern).
   - Otwiera lekki szklany popover `Viewport3DTrimPopover.tsx` (używający tokenów `--fm-*` w obu motywach: jasnym i ciemnym, z `container-type: inline-size` dla responsywnego układu, `role="status"` dla czytników ekranu przy zmianie presetów):
     - Szybkie presety: `Half X`, `Half Y`, `Half Z`, `Quarter`, `Octant`, `Slab` + `Off` / `Reset`.
     - Wybór trybu (`Off`, `Plane`, `Box`, `Octant`) i zakresu (`Whole scene`, `Selected object` — automatycznie dezaktywowany z wyjaśnieniem, gdy żaden obiekt nie jest zaznaczony).
     - Suwaki (`position`, opcjonalnie `azimuth` / `elevation` lub granice `X/Y/Z`), przełączniki `Flip`, `Interior cap`, `Cut guide`.
     - Sekcja `Dynamic Camera Peel`: przełącznik `Enable proximity peel`, wybór kształtu (`View plane` / `Radial lens`), stylu (`Smooth fade` / `Exact-depth dither`), suwaki `Peel depth` i `Fade softness`, oraz przełącznik `Rim highlight`.
2. **Menu `Camera` w `Viewport3DToolbar.tsx`**:
   - Szybki przełącznik checkbox `Dynamic proximity peel` bezpośrednio w menu kamery dla natychmiastowego włączenia bez otwierania popoveru Trim.
3. **Panel ustawień `Viewport3DSettingsContent.tsx` (zakładka `View`)**:
   - Dwie nowe sekcje `SettingsGroup`: `3D Trim & Cutaway` oraz `Dynamic Camera Peel`, w pełni zsynchronizowane ze store'em `viewport3dStore`.
4. **Komendy w `manifest.ts`**:
   - `viewport-3d.trim-toggle`, `viewport-3d.trim-reset`, `viewport-3d.dynamic-camera-peel-toggle`.
5. **Dostępność i style (`frontend.md` + Modern Web Guidance)**:
   - Prefiks klas `fm-`, wyłącznie tokeny `--fm-*`, brak hardcoded kolorów.
   - Obsługa `prefers-reduced-motion`, `prefers-reduced-transparency`, `@media (hover: hover)`, wyraźny `:focus-visible`.

---

## 5. Plan weryfikacji

1. **Testy jednostkowe (Vitest, TDD)**:
   - Regresje dwuwarstw: `viewport3DCameraClip.test.ts` (precyzja `near` i brak kolapsu na sferze), `TextureTransformGizmo.test.tsx` (`polygonOffset` = 1), `FdmCuboidLayer.test.ts` (`FrontSide` + dwuprzejściowa przezroczystość), `PrimitiveObjectLayer.test.tsx` (`FrontSide` + dwuprzejściowa przezroczystość), `viewport3DFdmTargetViews.test.ts` (brak duplikacji renderowanych komórek `object`/`region`), `viewport3dTopologyIndexModel.test.ts` (orientacja ścianek na zewnątrz).
   - 3D Trim i przekroje: `viewport3dTrimModel.test.ts`, `viewport3dTrimShader.test.ts`, `viewport3dVolumeCutCap.test.ts`, `TrimCutawayLayer.test.tsx`, `viewport3dStore.test.ts`.
   - UI i komendy: `Viewport3DTrimPopover.test.tsx`, `Viewport3DToolbar.test.tsx`, `Viewport3DSettingsContent.test.tsx`, `manifest.test.ts`.
2. **Bramki statyczne i higieny**:
   - `eslint . --max-warnings=0`, `typecheck`, `check:architecture-hygiene`, `check:api-hygiene`, `check:design`.
3. **Weryfikacja w prawdziwej przeglądarce WebGL (Playwright / Chromium)**:
   - Uruchomienie worktree w izolowanym środowisku DEV, sprawdzenie renderowania 3D bez `contextLost` i z 0 klatek w bezruchu:
     - kula 3D z teksturą magnetyczną przecięta przez `Half` i `Octant` (widoczne wnętrze z kolorową teksturą),
     - dynamiczne zbliżanie kamery z włączonym `Dynamic Camera Peel` (płynny zanik przednich warstw),
     - scena dwuwarstwowa oglądana z kątów ukośnych (brak przebijania dolnej warstwy),
     - oba motywy (**Light** i **Dark**) oraz wąski viewport.
