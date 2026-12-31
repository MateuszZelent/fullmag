# Frontend v2 - Shell, Main Menu, and Navigation

**Status:** Proposed architecture, layout revised 2026-11-20
**Date:** 2026-05-11

## 1. Shell Layout

The shell is module-driven. Reference: `docs/design/inspector-redesign/` (the
"Full app" mockup). The viewport fills the window behind every layer; the
bars, rails, panels and dock are glass layers above it.

```text
+------------------------------------------------------------------+
| Instance tabs: Home · session tabs · new session                 |
+------------------------------------------------------------------+
| App bar: logo · main menu · save/undo/redo · search (Ctrl+K)     |
|          · API state · Compute/Pause/Stop/Skip · theme · problems|
+------------------------------------------------------------------+
| Ribbon: context tabs + command groups (collapsible)              |
+---+---------------+------------------------------+-----------+---+
| L | Left panel    |   viewport toolbar (top)     | Right     | R |
| e | (Model,       |                              | panel     | i |
| f | Results,      |        live viewport         | (Inspector| g |
| t | Charts,       |                              | 3D View,  | h |
|   | Library, …)   |                              | Export, …)| t |
| r +---------------+------------------------------+-----------+ r |
| a | Bottom dock (full width between rails):      |           | a |
| i | Telemetry · Problems · Logs · Operations · … |           | i |
| l |                                              |           | l |
+---+----------------------------------------------+-----------+---+
| Status bar: state · session · version · mesh rev · problems · …  |
+------------------------------------------------------------------+
```

The dock spans the full width between the two rails and sits below the left
panel, the viewport and the right panel. Rails run the full height of the work
area.

### 1a. Activity rails (2026-11-20)

- The left rail switches the model-builder panels (Explorer tabs: Model,
  Results, Live charts, Library, **Outline** (`script-outline`, 8th tab per ADR 0091),
  and further tabs from `11-explorer-view.md`).
  The right rail switches the Inspector cards (Selection Inspector, 3D View
  settings, Export for PNG images and 3D models, History, Python script and
  further cards).
- Each rail item is an icon button with an accessible name, a tooltip, an
  active indicator and an optional count badge. Clicking the active item
  collapses its panel and the viewport takes the space. The right panel width is
  adjustable with a pointer and keyboard handle.
- Panels report their extent to the viewport as insets; the canvas is not
  resized by panel changes.
- The viewport toolbar floats at the top centre of the viewport and hides its
  less important groups when the viewport is narrow (container queries).

### 1b. Center viewport tabs, `Script` tab, and generalized Split-Screen (ADR 0091)

- Implementation status (2026-12-01): **target contract** (Split-Screen planned in Plan A Tasks 2–5; `Script` tab and `Outline` planned in Plan D Tasks 1–3).
- **Center tab order (`viewport-main` slot):** `3D Viewport` (`viewport-3d`) | `2D View` (`field-map`) | `Live Charts` (`live-charts`) | `Analysis` (`analysis-plots`) | **`Script`** (`script-editor`).
  - `workspace.script-view` is promoted from placeholder command status and exposed in menus/command search; `Sync Script` ribbon buttons in `Study` and `Automation` use declarative `commandId` bindings.
  - The CodeMirror 6 `EditorState` lives in session-scoped `scriptEditorStore` (`useSyncExternalStore`) so switching between `Script` and `3D Viewport` preserves buffer text, cursor, `# %%` folds, and `Ctrl+Z` history while honoring `ADR 0070` (inactive `viewport-3d` unmounts cleanly with `canvasCount === 0`).
- **Remount-free generalized Split-Screen (`ViewportTabHost` + `LayoutController`):**
  - `ViewportTabHost` always renders one stable `<ResizablePanelGroup>` tree inside `.fm-viewport-tabs__surface` in native visual order (slot 0 = left/top, slot 1 = right/bottom; zero CSS `row-reverse`/`column-reverse` so `react-resizable-panels` v4 pointer drag and keyboard arrow directions stay native) while mounting visible center `<MountedModule>` instances inside a single stable keyed React list (keyed by `moduleId`) rendered via `createPortal` into slot 0 / slot 1 DOM containers. Toggling split ON/OFF, switching orientation (`beside` / columns ↔ `below` / stacked), swapping sides (`reversed`), closing primary (`Analysis | 3D -> 3D`), or closing companion NEVER changes a surviving module's React parent, never remounts `viewport-3d` (`mountCount === 1`), and never loses its WebGL context.
  - Any distinct pair of center tabs can be displayed simultaneously (`viewportCompanion: { moduleId, placement: "beside" | "below", reversed?: boolean }`), and center viewport modules gate active data fetching on `isCenterModuleVisible(layout, moduleId)` so companion surfaces (e.g. `2D View` in `3D | 2D`) actively fetch and render.
  - Split controls in `.fm-viewport-tabs__bar` expose `Single`, `Split Right (beside)`, `Split Down (below)`, `Swap`, and companion tab selection, plus `Alt+Click` and a tab context menu. Default companion pairing selects `lastSpatialViewportMainModuleId` (`3D`/`2D`) when `Script` is active, and `Script` (or the first distinct center tab) when `3D`/`2D` is active.
  - In split mode, each pane renders a 28 px header tracking `focusedCenterPane: "primary" | "companion"` (updated on both pointer interaction and keyboard `onFocusCapture`), a pane tab selector, and close (`×`). Selecting a center tab targets `focusedCenterPane`; picking the already-mounted partner swaps via `reversed` without remounting.
- **Left rail 8th Explorer tab `Outline` (`script-outline`):** Displays `# %%` cells, constants and helper functions with usage counts, domain-grouped DSL commands, and clickable CST diagnostics. The `Model` tree stays unchanged and adds a `Go to Script` action.

The shell does not know which scientific workflow is active. It hosts slots and renders command/menu/ribbon contributions.

Shell chrome must use the shared shadcn/ui-style primitives for menu buttons, dropdowns, tabs, command palette, tooltips, and overflow behavior. The shell may add `fm-*` classes for Fullmag geometry, but must not hand-roll accessible menu, tab, or dialog primitives.

### Kontrakt nagłówka po audycie 26.10.2026

Pasek instancji jest nad nagłówkiem hosta, zgodnie z ADR 0069; osadzona instancja nie powiela paska. Nawigacja do Home pozostaje dostępna z nagłówka w obu przypadkach. Przy ograniczonej szerokości menu przechodzi do przycisku „Main menu”, który renderuje te same węzły, command ID i powody niedostępności. Żadna pozycja menu nie znika tylko wskutek breakpointu.

Transport globalny korzysta z jednego renderera dla stanu z sesją i bez niej. Pełny command ID pozostaje w `data-command-id`; `data-run-control` określa prezentację run/pause/stop/skip. Connection, execution i readiness pozostają odrębnymi osiami informacji. Wąski layout nie usuwa Stop ani dostępu do diagnostyki.

Przycisk zamknięcia obcej instancji ma własne pole co najmniej 24 px i nie nachodzi na nazwę lub port karty. Delete na karcie zamyka wyłącznie kartę, bez Stop; focus wraca do sąsiedniej karty lub Home. Przewijanie listy jest widoczne.

Aktywna karta zdalnego backendu (`remote`) nie renderuje pośredniego paska informacyjnego pomiędzy paskiem kart instancji a kartą nagłówka `app-menu`. Zamiast tego szczegóły i akcje połączenia zdalnego (adres endpointu z kopiowaniem i otwarciem linku, tryb uwierzytelniania, aktywna sesja lub projekt, powrót do lobby zdalnych sesji oraz `Disconnect`) są dostępne z dedykowanego przycisku połączenia zdalnego obok menu `Help` w głównym pasku aplikacji (oraz w nagłówku lobby zdalnego), który otwiera dedykowane okno modalne połączenia zdalnego.

### Pasek okna w aplikacji desktopowej

Główne okno Tauri z własnym API i okna uruchomionych skryptów otwierają się
zmaksymalizowane w obszarze roboczym systemu. Aplikacja wyłącza ramkę systemową
przed pierwszą maksymalizacją. Jeśli interfejs nie zgłosi gotowości przycisków
w ciągu 15 sekund, system przywraca ramkę dla tego okna. Pusty obszar w pasku
kart służy do przeciągania.
Podwójne kliknięcie zmienia rozmiar okna. Minimalizacja, przywracanie,
maksymalizacja i zamknięcie dotyczą wyłącznie okna wywołującego. Zamknięcie
zachowuje potwierdzenie zatrzymania skryptu. Tryb pracy Alt+Shift+F pozostaje
niezależny od rozmiaru okna. Przeglądarka, osadzona karta i zewnętrzny adres
`FULLMAG_UI_URL` zachowują dotychczasowe sterowanie.

## 2. Workspace Contexts

Top-level contexts are:

- `Workspace`
- `View`
- `Definitions`
- `Geometry`
- `Materials`
- `Physics`
- `Mesh`
- `Study`
- `Results`
- `Automation`

These are not separate pages or app shells. A context changes active ribbon groups, explorer filters, inspector defaults, viewport layer presets, and command availability.

## 3. Main Menu

The main menu renders command registry entries. It must not contain custom callback code.

| Menu | Command examples |
|---|---|
| `File` | new/open/save session, import, export Python, export artifacts |
| `Edit` | undo/redo transaction, duplicate, delete, rename, copy values |
| `View` | 3D, 2D, Script (`workspace.script-view`), Split View (`workspace.split-beside`, `workspace.split-below`, `workspace.split-swap`, `workspace.split-flip`, `workspace.split-close`), reset layout, overlays, diagnostics |
| `Definitions` | add material, add parameter, add named field |
| `Geometry` | add primitive, edit primitive parameters, transform, validate geometry, focus primitive display |
| `Mesh` | build selected object, build all, build shared-domain mesh, show quality, show shared-domain report |
| `Study` | add stage, run, pause, stop, resolve backend, show provenance |
| `Results` | open artifact, add chart series, export data |
| `Window` | toggle explorer, inspector, bottom dock, command palette |
| `Help` | docs, API contract, diagnostics, about runtime |

Menu items display capability state:

- available;
- unavailable because selection is wrong;
- unavailable because runtime capability is missing;
- degraded with explanation;
- active/running.

Geometry menu actions that create or edit objects open inspector drafts and commit through model transactions. Mesh menu actions that build topology submit backend mesh-build commands. The shell must not collapse both flows into one local callback path.

## 4. Navigation State

Adres opisuje miejsce w interfejsie. Przykładowe adresy lokalnej instancji

```text
/home/settings/resources
/session/S42~disk/3dview
/session/S42~disk/3dview/objects/free-layer/material?context=materials&dock=logs
/session/S42~disk/2dview/airbox/visualization
/session/S42~disk/live-charts?right=live-chart-tool&drawer=entries&tool=measure
```

| Część | Znaczenie |
|---|---|
| `<id>~<slug>` | Dokładne ID sesji i etykieta z nazwy. Zmiana nazwy zachowuje cel. |
| Widok środkowy | `3dview`, `2dview`, `live-charts`, `script` lub `analyze`. Bez wskazania widoku obowiązuje domyślny widok sesji. |
| Zaznaczenie | `objects/<id>/…`, `airbox/…` lub `nodes/<id>`. Segmenty są kodowane osobno. Kolejne `selected` przechowują uporządkowany wybór wielu obiektów. |
| Nawigacja | `context` wybiera zwykłą kartę wstążki. `ribbonBaseFor` oznacza ręczny powrót z karty kontekstowej wskazanego modułu do zwykłej karty. `left` wybiera widoczną kartę Explorera, `tree` drzewo zaznaczenia, `run` przebieg, `rev` rewizję sceny dla identyfikatorów pozycyjnych. |
| Inspector | `right` wybiera panel, `tab` zakładkę, a powtarzalne `section` i `closed` zmieniają domyślne rozwinięcie sekcji. `drawer`, `plugin` i `tool` dotyczą Analyze i Live Charts. |
| Wykresy | `chart` i `pane` wybierają kartę i panel Live Charts. `chartTab`, `chartSection` oraz `chartClosed` opisują niezależny Inspector wykresu. W Analyze `surface` i `analysisSplit` działają w granicach możliwości wtyczki. |
| Panele | `dock`, `collapsed` i `hide` ustawiają dolną kartę oraz widoczność paneli. `split`, `placement`, `focus` i `reversed` opisują podział środkowego widoku. |

`TabRouteSync` zapisuje zatwierdzoną zmianę miejsca przez `pushState`.
Zmiany rozwinięcia, kanonizacja, zmiana nazwy i korekty celu używają
`replaceState`. Parametry instancji API i diagnostyki pozostają w adresie.
Jeśli niezapisany formularz blokuje Wstecz/Dalej, powrót do przyjętego
indeksu historii zachowuje następne wpisy. F5 odświeża stronę z ostrzeżeniem
przeglądarki przy niezapisanej edycji. Polecenie `study.run` nie ma skrótu
klawiszowego. Użytkownik uruchamia je przyciskiem **Compute** lub przez
**Study → Compute Study**.

Odtwarzanie czeka na potwierdzenie sesji i dostępność danych. Nowsze żądanie
zastępuje wcześniejsze. Brak sesji prowadzi do Home. Po zniknięciu gałęzi
obiektu pozostaje jego jednoznaczny korzeń, a po zniknięciu obiektu wybór jest
czyszczony. Niedostępna zakładka otwiera domyślną zakładkę panelu.
Zawartość formularzy, poświadczenia, ścieżki plików, rozmiary kolumn i zakresy
wykresów pozostają poza adresem. Kamera i warstwy używają bieżącego stanu sesji.
Zasady innych instancji i starszych linków określa [ADR 0069](../../adr/0069-control-room-instance-tabs.md).

### Karta Analyze i przewijanie Explorera

Adres `/analyze/analyze-<id>` wskazuje niezależną kartę Analyze Studio.
Nowe identyfikatory mają 128 losowych bitów. F5 przywraca kartę z
`sessionStorage`, także dla starszych numerowanych kart. Wklejenie nowego
adresu w osobnej karcie tej samej przeglądarki pozwala skopiować widok od
otwartego właściciela przez `BroadcastChannel`. Obie strony muszą mieć to
samo źródło strony, partycję pamięci przeglądarki, bazę API i przypięcie
instancji. Dla źródeł danych wymagane jest też potwierdzenie tożsamości
procesu API. Pusty widok działa podczas przerwy w dostępie do sesji.

Kopia otrzymuje własny adres przez `replaceState`. Zachowuje moduł i panele.
Uchwyty do lokalnej pamięci wyników pochodnych pozostają u właściciela.
Brak odpowiedzi w ciągu 1,5 s, sprzeczne odpowiedzi, wyłączony kanał,
przekroczenie limitu 256 Ki znaków albo zapełnienie listy kart prowadzą do
Home. Późniejszy wybór użytkownika ma pierwszeństwo. Adres nie służy do
przenoszenia połączeń zdalnych ani udostępniania danych innym osobom.

Explorer w obrębie karty przeglądarki pamięta filtr sesji, rozwinięte
gałęzie i pionową pozycję każdego drzewa. Po F5 z tym samym wyborem
odtwarza przewinięcie również wtedy, gdy użytkownik przewinął zaznaczony
wiersz poza ekran lub zwinął jego gałąź. Uwzględnia wiersze doładowane
podczas startu. Jeśli drzewo jest krótsze, przeglądarka ogranicza pozycję
do jego końca. Ręczne przewinięcie przerywa przywracanie. Wejście do
innego węzła nadal rozwija ścieżkę i odsłania wybór. Pozycja, rozwinięcia
i filtr nie wchodzą do adresu udostępnianego innym osobom.

Przy pustej scenie bez siatki domyślny widok
2D wyświetla wskazówkę o dodaniu obiektu i pomija pobieranie przekroju.
Monitory, zapisane wyniki i błędy zasobów zachowują własną obsługę.

## 5. Context Switching

Switching context may:

- change active ribbon tab;
- set explorer filter tab;
- activate inspector default section;
- set viewport layer preset;
- focus a module slot.

Switching context must not:

- replace the shell;
- reset session state;
- remount the API client;
- destroy the 3D renderer unless the active viewport module is actually disabled;
- rewrite physics state;
- hide unsupported commands without explanation.

## 6. Layout Persistence

Persist:

- panel open/closed state;
- panel sizes;
- active module per slot;
- viewport split companion (`moduleId`, `placement: "beside" | "below"`, `reversed`), validated on restore to drop self-paired (`moduleId === activeViewportMainModuleId`), unknown, or malformed entries;
- viewport split ratio;
- selected ribbon tab;
- user debug overlay preferences.

Do not persist:

- server resources;
- field buffers;
- mesh topology;
- command completion;
- selected values that must be restored from canonical resource identity.

## 7. Error Boundaries

Each module root is wrapped by `ModuleBoundary`. A module crash shows:

- module id;
- slot id;
- error summary;
- reset module button;
- disable module for this session button in development mode;
- diagnostics link.

A module crash must not unmount the full shell or API provider.

## 8. Mobile and Small Screens

Frontend v2 is desktop-first, but small screens should degrade predictably:

- explorer and inspector become drawer panels;
- ribbon groups collapse into command palette and overflow menu;
- viewport remains the primary area;
- bottom dock collapses to tabs;
- no separate mobile product tree is introduced.
