# Zunifikowany, responsywny system powiadomień Toast w Control Room

- **Data:** 2026-12-13
- **Status:** Zatwierdzony do realizacji (Podejście 1)
- **Obszar:** `apps/control-room` (UI / Kernel / Design System / QA)
- **Gałąź / worktree:** `antigravity/unified-toast-system-20261213` (`worktrees/unified-toast-system-20261213`)

---

## 1. Cel i diagnoza fragmentacji (stan wyjściowy)

Celem przebudowy jest zastąpienie trzech rozproszonych, wzajemnie niespójnych mechanizmów powiadomień ulotnych jednym produkcyjnym, dostępnym (WCAG 2.2) i responsywnym systemem powiadomień **Toast** dla `apps/control-room`, działającym spójnie na każdym ekranie (Home, reconnect, tryb tylko do odczytu, aktywna sesja), ponad wszystkimi portalami i natywnymi oknami modalnymi, w obu motywach Catppuccin (Mocha i Latte).

Audyt kodu wykazał, że dotychczasowe powiadomienia były rozbite na trzy niezależne systemy oraz kolidowały z innymi stałymi elementami nakładkowymi:

### 1.1. Trzy rozproszone systemy powiadomień

| Wymiar | System A (`.fm-toast`, Radix Toast) | System B (`.fm-notifications__toast`, EventBus) | System C (`InspectorTemplate` `onNotify` / `statusToast`) |
| --- | --- | --- | --- |
| Implementacja | `src/shared/ui/Toast.tsx` (`@radix-ui/react-toast`), `CommandFeedbackPresenter.tsx`, `CommandFeedbackController.ts` | `src/modules/overlay/NotificationsSurface.tsx`, `NotificationsSurfaceModel.ts` | `InspectorTemplate.tsx` (`ctx.notify()` — 26 wywołań w 14 plikach, 18 hostów) |
| Arkusz CSS | `src/design/styles/primitives.css` (linie 857–1017, 1680) | `src/design/styles/dialog-notifications.css` (linie 1–76) | Brak (niewidoczny `<span className="sr-only" role="status">`) |
| Montowanie | 4 osobne gałęzie w `WorkspaceShellClient.tsx` (resetuje stan/timery przy zmianie trybu powłoki) | Wyłącznie w `CommandPaletteModule.tsx` przy `hasSession === true` (ciche gubienie błędów na Home/reconnect) | 13/18 hostów pomija `onNotify` (cichy drop); 2/18 przekazuje no-op `() => undefined`; 3/18 renderuje wyłącznie `sr-only` |
| Pozycja i `z-index` | `fixed; bottom: 16px; right: 16px; z-index: --fm-z-toast (200)` — **nachodzi na 26 px `.fm-status-bar`** | `fixed; bottom: 44px; right: 16px; z-index: --fm-z-overlay (120)` — poniżej popoverów/tooltipów/sheetów (`130–150`) | Brak widocznej karty |
| Wygląd i warianty | `data-variant="default\|success\|warning\|error"`, szkło bez ikon i bez paska akcentu | `data-kind="success\|error"`, lewy pasek 3 px + tint `color-mix`, brak ikon, brak `forced-colors` | Niewidoczny |
| Żywotność i UX | Auto-dismiss 4–10 s, pauza hover/focus, przycisk akcji, licznik `×N` | Sztywny `setTimeout(5000)`, **brak pauzy przy hover/focus/otwartych `<details>`**, brak obsługi klawiatury | Nigdy nie czyści komunikatu, duplikaty nie wywołują ponownego odczytu |
| Sprzężenie uboczne | Zamknięcie toastu wywoływało `controller.dismiss(id)` i **usuwało status/kropkę z przycisków Ribbona** (`RibbonModule.tsx`) | Brak `resource:load-failed` w `overlay/manifest.ts` | Brak spójnej sygnatury wariantów |

### 1.2. Pułapka kontekstu warstw (`isolation: isolate`) i kolizja w prawym dolnym rogu

1. **Uwięziony kontekst warstw (`layout.css:24-27`):** kontener `.fm-workspace-shell` deklaruje `isolation: isolate; overflow: hidden;`. Ponieważ zarówno `CommandFeedbackPresenter` (Radix `Toast.Viewport` nie portuje się do `document.body`), jak i `NotificationsSurface` renderowały **wewnątrz** `.fm-workspace-shell`, nawet `--fm-z-toast: 200` przegrywał ze wszystkimi portalami Radix zamontowanymi na `document.body` (`Dialog`, `Sheet`, `Select`, `Popover`, `Tooltip`) oraz z natywnym browserowym **Top Layer** (`<dialog>.showModal()` w `PointsTableDialog.tsx` i `AnalyzeCalculationRunsShelf.tsx`).
2. **Klaster kolizyjny w prawym dolnym rogu:** w jednym narożniku konkurowały ze sobą:
   - `.fm-status-bar` (wysokość `26 px`),
   - `.fm-toast-viewport` (`bottom: 16px`, maks. 3 karty),
   - `.fm-simulation-startup__restore` (`bottom: 32px`, `right: 16px`, `z-index: 120`),
   - `.fm-notifications` (`bottom: 44px`, maks. 3 karty).
   W skrajnym przypadku dwa niezależne stosy mogły wyświetlić **do 6 nakładających się kart**, zasłaniając pasek statusu i pigułkę przywracania symulacji.
3. **Luki responsywności i dostępności:** żaden z systemów nie posiadał zapytań `@media`/`@container`, bezpiecznych wcięć `env(safe-area-inset-*)` ani jednostek `dvw`/`dvh`. Błędy zasobów używały `aria-live="polite"` zamiast `role="alert"` i znikały po 5 sekundach nawet podczas czytania sekcji `<details>`, a brak ikon semantycznych naruszał wymóg WCAG 1.4.1 oraz `09-css-design-system.md §7`.

---

## 2. Porównanie podejść i wybór Podejścia 1

Rozważono trzy warianty architektoniczne:

| Kryterium | Podejście 1 (Wybrane): Własny `ToastStore` + natywny `popover="manual"` + fallback portalowy | Podejście 2: Zewnętrzna biblioteka (`sonner`) lub rozbudowa `@radix-ui/react-toast` | Podejście 3: Drobne poprawki osobno w Systemie A i Systemie B |
| --- | --- | --- | --- |
| Nowe zależności npm | **Zero** (dodatkowo usuwa użycie `@radix-ui/react-toast`) | Nowa paczka (`sonner`) lub utrzymanie ograniczeń Radix | Brak, ale zachowuje fragmentację |
| Wyjście ponad `isolation: isolate` i `<dialog>.showModal()` | **Pełne** — portal do `document.body` + natywny Top Layer `popover="manual"` | Brak natywnego Top Layer w Radix/Sonner (przegrywa z `<dialog>.showModal()`) | Wymagałoby ręcznego portalu w obu systemach |
| Dostępność (`ariaNotify`, live regions, supresja modalna, pauza `<details>`) | **Pełna kontrola** nad kolejkowaniem, pauzowaniem i brakiem podwójnego odczytu | Ograniczona wewnętrznym DOM biblioteki | Rozbieżne zachowanie między systemami |
| Spójność z warstwami CSS (`@layer fm-primitives`) i Catppuccin | **100%** — jeden plik `src/design/styles/toast.css`, zero surowych hexów | Konieczność nadpisywania zewnętrznych stylów | Dwa konkurencyjne arkusze CSS |
| Kontrakt DOM dla testów i skryptów smoke/QA | Jednolity (`.fm-toast`, `data-variant`, `data-toast-source`, `data-command-*`) | Wymaga adapterów wokół wewnętrznego DOM | Podwójne selektory w 6 skryptach |

**Decyzja:** Wybrano **Podejście 1**. Zapewnia ono pełną kontrolę nad Top Layer, dostępnością WCAG 2.2, supresją przy otwartych modalach, integracją z tokenami Catppuccin i warstwami kaskady CSS, przy zerowym narzucie nowych zależności i pełnym wyeliminowaniu fragmentacji.

---

## 3. Architektura `ToastStore` i `ToastHost`

### 3.1. Własność stanu i kontrakt TypeScript (`src/shared/ui/toastStore.ts`)

Zgodnie z `04-state-management.md` i `frontend-v2-state-hygiene` stan toastów jest **współdzielonym, ulotnym stanem UI**: nigdy nie jest zapisywany w `localStorage`, nie przechowuje zasobów serwerowych, nie wykonuje `fetch` i nie używa mutowalnego React Context. Umieszczenie store w `src/shared/ui/` umożliwia jego konsumpcję z `src/shared/*`, `src/kernel/*` i `src/modules/*` bez łamania granic modułów (`check:architecture-hygiene`).

Kluczowe elementy API:
- Typy: `ToastVariant = "info" | "success" | "warning" | "error"`, `ToastSource = "command" | "resource" | "mesh" | "inspector" | "system"`, `ToastActionSpec`, `ToastOptions`, `ToastRecord`, `ToastAnnouncement`, `ToastStoreSnapshot`, `ToastStore`.
- Fabryka `createToastStore()` (dla izolowanych testów Vitest z fake timers), domyślna instancja `toastStore`, obiekt wygodny `toast` (`notify`, `info`, `success`, `warning`, `error`, `dismiss`, `dismissBySource`, `dismissAll`) oraz hook `useToastSnapshot(store = toastStore)`. Dodatkowo metoda `updateAction(id, action)` umożliwia cichą aktualizację przycisku akcji istniejącego wpisu (bez podbijania `repeatCount`, bez ponownego ogłoszenia czytnika i bez powtarzania animacji wejścia; podpięcie akcji do czasowego toastu przełącza go na `durationMs: null`).
- **Bezpieczeństwo SSR (`frontend.md §10`):** `useToastSnapshot` używa `useSyncExternalStore(subscribe, getSnapshot, () => EMPTY_TOAST_SNAPSHOT)` z zamrożonym pustym snapshotem serwerowym.

### 3.2. Czasy życia (TTL), deduplikacja i pauzowanie timerów

- **Domyślne czasy trwania:**
  - `success`: `4000 ms`,
  - `info`: `5500 ms`,
  - `warning`: `8000 ms` (albo `null`, jeśli karta zawiera `action` lub `technical`),
  - `error`: `null` (trwały aż do ręcznego zamknięcia — zgodne z wytycznymi *persistent toast notifications* i eliminujące losowe wyścigi 5 s w testach browserowych).
  - Każde powiadomienie z przyciskiem `action` domyślnie jest trwałe (`durationMs: null`), chyba że wywołujący poda jawny limit czasu.
- **Deduplikacja i `repeatCount`:**
  - Najpierw dopasowanie po jawnym `id` (aktualizacja w miejscu — np. przejście komendy `pending -> completed/failed` zachowuje tożsamość karty; identyczne `title`, `description`, `variant` i `commandStatus` podbijają `repeatCount`).
  - W przeciwnym razie dopasowanie po `dedupeKey` (domyślnie `${source}:${variant}:${title}:${description ?? ""}`): przesuwa wpis na koniec stosu, inkrementuje `repeatCount` (`×2`, `×3`, ...) i resetuje pozostały czas.
  - Wewnętrzny bufor jest ściśle ograniczony do **maks. 20 rekordów** (najstarsze wpisy inne niż `error` są usuwane jako pierwsze).
- **Wstrzymywanie odliczania per-toast:** każdy czasowy wpis przechowuje dokładny pozostały czas (`remainingMs`) oraz zbiór powodów pauzy `pauseReasons: Set<"hover" | "focus" | "details" | "visibility" | "modal">`. Odliczanie biegnie wyłącznie, gdy `pauseReasons.size === 0`, `durationMs !== null` oraz `!closing`.

### 3.3. Top-layer `popover="manual"` z fallbackiem i kontrolą animacji wyjścia (`Toast.tsx`, `toastMotion.ts`)

- **Jedno montowanie u korzenia:** `<ToastHost />` jest montowany **raz** w `WorkspaceShellClient.tsx`, poza kontenerem `.fm-workspace-shell`, i po hydracji renderuje się przez `createPortal(..., document.body)`.
- **Natywny Top Layer + fallback:** klient wykrywa `supportsNativePopover = typeof HTMLElement !== "undefined" && Object.hasOwn(HTMLElement.prototype, "popover")`.
  - W trybie natywnym (`data-popover-mode="native"`) kontener otrzymuje atrybut `popover="manual"` przez `ref.setAttribute("popover", "manual")` oraz bezpiecznie wywołuje `showPopover()` / `hidePopover()` w blokach `try/catch` (ukrycie następuje dopiero po zakończeniu aktywnych przejść wyjścia).
  - W trybie fallback (`data-popover-mode="fallback"`) stos używa `position: fixed; z-index: var(--fm-z-toast)` bezpośrednio pod `<body>`.
- **Pomocnik animacji (`src/shared/ui/toastMotion.ts`):** implementuje leniwą sondę DOM `canTransitionDisplay()` (obejście błędu Firefox 1882408 i reguły `0.01ms !important` z `base.css`), `supportsTopLayerExit()` oraz `runToastExitTransition(el, onComplete)` oparty na `el.getAnimations({ subtree: true })` (natychmiastowe zakończenie dla pustej listy animacji lub `prefers-reduced-motion: reduce`, z bezpiecznikiem czasowym `450 ms`).

### 3.4. Ogłoszenia dla czytników ekranu (`ariaNotify` + live regions)

- Zewnętrzny, **zawsze zamontowany** (poza `[popover]`, nigdy `display: none`) kontener `.fm-visually-hidden` zawiera dwa dedykowane regiony:
  - `<div role="status" aria-live="polite" aria-atomic="true">` (dla `info`, `success`, `warning`),
  - `<div role="alert" aria-live="assertive" aria-atomic="true">` (wyłącznie dla `error`).
- Jeśli przeglądarka obsługuje `document.ariaNotify` (`"ariaNotify" in document`), ogłoszenie wysyłane jest przez `document.ariaNotify(text)`, a awaryjne regiony `live` pozostają puste (zapobiega podwójnemu odczytowi).
- W przeciwnym razie tekst trafia wyłącznie do jednego odpowiedniego, pustego w JSX regionu sterowanego imperatywnie przez `ref` (`textContent`, bez dzieci tekstowych zarządzanych przez Reacta — z czyszczeniem i ponownym wstawieniem w kolejnej klatce przy identycznym powtórzeniu). Po opróżnieniu kolejki (`items.length === 0`) store zeruje `announcement = null`, aby zapobiec odtwarzaniu nieaktualnych komunikatów przy ponownym zamontowaniu hosta.
- Format komunikatu zawiera wyłącznie widoczny tytuł, opcjonalny opis i sufiks `" Actions available."` przy obecności przycisku akcji — bez etykiet przycisków (`Dismiss`) ani surowych zrzutów `technical`.
- Pojedyncze karty `<article class="fm-toast">` **nie otrzymują** atrybutów `role="status"`, `role="alert"` ani `aria-live`.

### 3.5. Supresja modalna i zarządzanie fokusem

- **Supresja modalna:** `<ToastHost />` obserwuje `document.body` poprzez `MutationObserver` (z `attributeFilter` obejmującym `open`, `data-state`, `aria-modal`, `role`, `hidden`, `aria-hidden`, `data-aria-hidden`, `inert` i `data-scroll-locked`, oraz nasłuchuje `document.visibilitychange`), wykrywając:
  - oznaczenie samego `.fm-toast-viewport` jako nieaktywnego/ukrytego przez aktywną warstwę modalną (`aria-hidden="true"`, `data-aria-hidden="true"` lub `inert` — m.in. przez `hideOthers()` / `inertOthers()` w Radix `<Select>`, `<DropdownMenu>`, `<ContextMenu>`, `<Dialog>`, `<Sheet>` i modalnym `<Popover>`; samo `<ToastHost />` nigdy nie ustawia tych atrybutów na `.fm-toast-viewport`, więc brak pętli sprzężenia zwrotnego),
  - otwarte natywne `dialog:modal` (z `try/catch` dla JSDOM),
  - otwarte `[role="dialog"][aria-modal="true"]:not([data-state="closed"])` oraz `[role="alertdialog"]:not([data-state="closed"])`,
  - otwarte modalne popupy Radix przy aktywnym `body[data-scroll-locked]` (`[role="listbox"][data-state="open"]`, `[role="menu"][data-state="open"]`, `[role="dialog"][data-state="open"]`, `[role="alertdialog"][data-state="open"]`, `[data-radix-popper-content-wrapper]`),
  - otwarte modale `@radix-ui/react-dialog` (`Dialog`, `Sheet`, Command Palette), które renderują `[role="dialog"][data-state="open"]` bez `aria-modal="true"` — rozpoznawane po otwartym overlayu modalnym (`[data-slot="dialog-overlay"][data-state="open"]`, `[data-slot="sheet-overlay"][data-state="open"]`, `[data-slot="alert-dialog-overlay"][data-state="open"]`, `.fm-command-palette__overlay[data-state="open"]`) lub znacznikach inert na `document.body` (`body[data-scroll-locked]`, bezpośrednie dziecko `body > [data-aria-hidden="true"]`), co utrzymuje niemodalne Popovery, Tooltips i HoverCardy bez supresji.
  - Przy aktywnym modalu lub modalnym popupie `setModalSuppressed(true)` pauzuje wszystkie timery powodem `"modal"`, zamyka popover z Top Layer (`hidePopover()`) — zapobiegając zasłanianiu opcji portali Radix przez warstwę Top Layer — i kolejkuje nowe powiadomienia bez ogłoszeń głosowych.
  - Po zamknięciu warstwy modalnej (`true -> false`) stos ponownie promuje popover (jeśli kolejka jest niepusta), wznawia timery i emituje jedno zagregowane ogłoszenie wyłącznie dla zdarzeń zebranych w czasie supresji (bez powtarzania już ogłoszonych kart).
- **Fokus i klawiatura:**
  - Pojawienie się toastu ani `showPopover()` **nigdy nie kradnie fokusu**.
  - Wejście fokusu z zewnątrz zapisywane jest w `lastExternalFocusRef`.
  - Naciśnięcie `Escape` wewnątrz karty zamyka aktywną kartę i wywołuje `stopPropagation()`, nie przerywając innych interakcji powłoki.
  - Zamknięcie karty posiadającej fokus przenosi fokus na przycisk zamknięcia następnej karty (lub poprzedniej dla ostatniej), a po opróżnieniu stosu przywraca fokus do `lastExternalFocusRef.current` (o ile element pozostaje w DOM).

### 3.6. Kanoniczna struktura DOM

```html
<section role="region" aria-label="Notifications" class="fm-toast-viewport" data-placement="bottom-end|top" data-popover-mode="native|fallback">
  <!-- Opcjonalny pasek .fm-toast-overflow (+N more / Dismiss all) renderowany nad listą -->
  <ul class="fm-toast-list" role="list">
    <li class="fm-toast-item" data-closing="">
      <article
        class="fm-toast"
        data-toast-id="..."
        data-variant="info|success|warning|error"
        data-toast-source="command|resource|mesh|inspector|system"
        data-command-id="..."
        data-command-status="..."
        data-closing=""
        data-expanded="true|false"
        tabindex="-1"
      >
        <span class="fm-toast__icon" aria-hidden="true"><!-- Lucide: Info | CircleCheck | TriangleAlert | OctagonX --></span>
        <div class="fm-toast__body">
          <strong class="fm-toast__title">...<span class="fm-toast__repeat"> ×2</span></strong>
          <p class="fm-toast__description">...</p>
          <details class="fm-toast__technical">
            <summary>Technical details</summary>
            <code>...</code>
          </details>
        </div>
        <div class="fm-toast__actions">
          <button type="button" class="fm-toast__action">...</button>
          <button type="button" class="fm-toast__close" aria-label="Dismiss ..."><!-- Lucide X --></button>
        </div>
      </article>
    </li>
  </ul>
</section>
```

---

## 4. Architektura CSS (`src/design/styles/toast.css`)

Arkusz `src/design/styles/toast.css` jest importowany w `apps/control-room/app/globals.css` w warstwie `layer(fm-primitives)`, zastępując usunięty `dialog-notifications.css`. Wszystkie dawne reguły `.fm-toast*` zostały usunięte z `primitives.css`, dzięki czemu `toast.css` jest **jedynym właścicielem wizualnym** powiadomień.

- **Tokeny Catppuccin (Mocha i Latte) i powierzchnia glass:**
  - Zero surowych kodów hex; tło karty bazuje na `color-mix(in oklab, var(--fm-toast-accent, var(--fm-info)) var(--fm-toast-tint, 6%), var(--fm-glass-strong))` (interpolacja `in oklab`, nigdy `in oklch`), z jednolitym obramowaniem `1px solid` o subtelnym semantycznym tincie, **wewnętrznym pionowym paskiem akcentu** (`.fm-toast::before`: `inset-block: 10px; inset-inline-start: 4px; inline-size: 3px; border-radius: var(--fm-radius-pill); background: var(--fm-toast-accent); pointer-events: none;`, który nie zniekształca zaokrąglenia `16px` i pozostawia klarowny margines dla ikony), rozmyciem `var(--fm-glass-backdrop)` oraz cieniem `var(--fm-elevation-md), inset 0 1px 0 var(--fm-glass-highlight)`.
  - Warianty (`info`, `success`, `warning`, `error`) mapują się na semantyczne tokeny akcentu (`--fm-info`, `--fm-success`, `--fm-warning`, `--fm-danger`) oraz tokeny tekstowe spełniające WCAG AA (`--fm-*-text`).
  - `@media (prefers-reduced-transparency: reduce)` dziedziczy nieprzezroczysty `--fm-bg-panel` z `theme.css` i zeruje tint (`--fm-toast-tint: 0%`).
  - `@media (forced-colors: active)` jawnie przywraca `Canvas`, `CanvasText`, obramowania `1px solid CanvasText` z `border-inline-start-width: 3px` oraz `outline: 2px solid Highlight` dla `:focus-visible`.
- **Responsywność desktop / mobile, margines oddechu viewportu i koordynacja kolizji:**
  - **Oddech dla cieni i pierścieni fokusu:** kontener `.fm-toast-viewport` (`overflow-y: auto; overscroll-behavior: contain;`) otrzymuje wewnętrzny padding oddechu (np. `padding: var(--fm-space-3)`) ze skompensowanym `inset` i `inline-size`, dzięki czemu zewnętrzny cień `--fm-elevation-md` oraz pierścień `--fm-focus-ring` nigdy nie są przycinane na krawędzi obszaru przewijania, podczas gdy wizualna krawędź kart pozostaje wyrównana z siatką (`--fm-space-4` na desktopie / `--fm-space-3` na mobile) i mieści się w `100dvw`.
  - **Desktop (`>= 760px`):** prawy dolny róg nad paskiem statusu (`--fm-status-height + --fm-space-3 + env(safe-area-inset-bottom, 0px)` skompensowane o padding viewportu), szerokość kart do `24rem` w obrębie `100dvw`, maksymalna wysokość `min(45dvh, calc(100dvh - var(--fm-menu-height) - var(--fm-status-height) - 2rem))`, limit **maks. 3 widocznych kart**.
  - **Koordynacja z `.fm-simulation-startup__restore` bez JS:** selektor `body:has(.fm-simulation-startup__restore:not(.fm-stage-recovery-notice)) .fm-toast-viewport` podnosi stos ponad pigułkę przywracania w prawym dolnym rogu, ignorując lewostronny `.fm-stage-recovery-notice`.
  - **Wąskie ekrany (`< 760px`, aż do `320×256` CSS px — WCAG 1.4.10 Reflow):** pozycjonowanie u góry pośrodku (`inset: max(var(--fm-space-3), env(safe-area-inset-top, 0px)) auto auto 50%; translate: -50% 0;` ze skompensowanym paddingiem viewportu), limit **maks. 2 widocznych kart**, dzięki czemu powiadomienia nie zasłaniają dolnych arkuszy, docka ani klawiatury ekranowej.
- **Zapytania kontenerowe i typografia:**
  - Każdy element `.fm-toast-item` definiuje `container: fm-toast / inline-size;`.
  - Poniżej `@container fm-toast (inline-size < 20rem)` kolumna akcji `.fm-toast__actions` przenosi się do osobnego wiersza (`grid-column: 1 / -1; justify-content: flex-end; flex-wrap: wrap;`), nie zgniatając tekstu.
  - Karty używają `min-block-size: 44px` (nigdy sztywnej wysokości — WCAG 1.4.4 200% zoom i WCAG 1.4.12 text spacing), `min-inline-size: 0`, `text-wrap: balance` / `pretty` oraz `overflow-wrap: break-word` / `anywhere` (bez ucinania tytułów przez `text-overflow: ellipsis`).
- **Ruch (`@starting-style` i `prefers-reduced-motion`):**
  - Ponieważ `base.css:91-100` wymusza `0.01ms !important` dla `prefers-reduced-motion: reduce`, wszystkie reguły `transition`, `translate` oraz `@starting-style` są objęte przez `@media (prefers-reduced-motion: no-preference)` z osobną deklaracją `transition-behavior: allow-discrete`. Na wąskich widokach (`max-width: 759px`, `data-placement="top"`) nadpisanie `@starting-style` używa `translate: 0 -12px`, aby kierunek wejścia był spójny z górnym zakotwiczeniem i wyjściem w górę. W trybie `reduce` (oraz przy `:root[data-theme-switching]`) nie uruchamiają się żadne animacje ani przesunięcia.
- **Cele dotykowe (WCAG 2.5.8 / 2.5.5):** przyciski akcji i zamknięcia mają min. `--fm-control-height-compact` (`>= 28 px`) na desktopie i powiększają się do `44px × 44px` przy `@media (pointer: coarse)`. Przycisk zamknięcia jest zawsze widoczny.

---

## 5. Unifikacja źródeł powiadomień

### 5.1. Komendy i rozdzielenie Ribbona (`CommandFeedbackController` + `CommandFeedbackPresenter`)

- `CommandFeedbackPresenter.tsx` zostaje uproszczony do **bezgłowego mostu** (zwraca `null`, bez importów `@radix-ui/react-toast`), który synchronizuje snapshot `CommandFeedbackController` do `toastStore` z `source: "command"`, `id: notice.id`, `commandId`, `commandStatus` oraz zachowanymi przyciskami akcji `Review failure` i `Diagnostics`.
- **Kluczowe rozdzielenie od `RibbonModule`:** zamknięcie toastu przez użytkownika **nie wywołuje** `controller.dismiss(notice.id)`. Most lokalnie zapamiętuje zsynchronizowaną trójkę `(notice.id, notice.revision, notice.updatedAtMs)`, aby toast nie powrócił do momentu rzeczywistej aktualizacji powiadomienia (np. zmiana statusu `pending -> completed/failed` lub wzrost `repeatCount`), natomiast `RibbonModule` i `ribbonContributions.tsx` zachowują kropkę statusu oraz tooltip dla komendy. Gdy asynchronicznie rozwiąże się zasób `stageRecovery` i akcja widocznego toastu awansuje z `Diagnostics` do `Review failure`, most wywołuje ciche `store.updateAction(notice.id, mapped.action)` — bez usuwania/ponownego tworzenia karty, bez zawyżania `repeatCount` i bez ponownego ogłoszenia przez czytnik ekranu.
- Czyszczenie stanu przy zmianie sesji / resecie wywołuje `toastStore.dismissBySource("command")`.

### 5.2. Zdarzenia EventBus (`KernelNotificationBridge` + `notificationToastMapper.ts`)

- Czysta logika formatowania z `NotificationsSurfaceModel.ts` trafia do `src/kernel/layout/notificationToastMapper.ts`, eksportując:
  - `mapMeshTopologyRenderedToToast(payload)` (`source: "mesh"`, `variant: "success"`, komunikat `"Mesh built"`),
  - `mapResourceLoadFailedToToast(payload)` (`source: "resource"`, `variant: "error"`, komunikaty `"Quantity data unavailable"` / `"Resource load failed"`, opis techniczny `"Log resource:load-failed ..."`, stabilny `dedupeKey` umożliwiający zwijanie identycznych błędów 503 z różnych endpointów).
- `KernelNotificationBridge.tsx` subskrybuje `mesh:topology-rendered` oraz `resource:load-failed` i jest zamontowany **raz** w korzeniu `WorkspaceShellClient.tsx` — działa również na ekranie Home, w trakcie reconnectu i w trybie tylko do odczytu.
- Usunięto duplikaty: `NotificationsSurface.tsx`, `NotificationsSurfaceModel.ts`, wywołanie `<NotificationsSurface />` w `CommandPaletteModule.tsx` oraz wygaszoną deklarację nasłuchu w `src/modules/overlay/manifest.ts`.

### 5.3. Wszystkie 18 hostów Inspektora (26 wywołań `ctx.notify()`)

- W `src/modules/inspector/template/InspectorTemplate.tsx` dodano funkcję `inferInspectorToastVariant(title, description)` oraz domyślną obsługę `ctx.notify(title, description, options?)` kierującą wywołania bezpośrednio do `toastStore.notify({ source: "inspector", ... })`, gdy host nie podaje własnego `onNotify`.
- Zachowano wsteczną kompatybilność dla jawnie przekazywanego propu `onNotify` (np. w testach jednostkowych lub niestandardowych hostach).
- Usunięto 2 nadpisania no-op `onNotify={() => undefined}` (`FrozenSpinsInspectorPanel.tsx`, `TopologicalChargeExtensionPanel.tsx`) oraz 3 niewidoczne stany `statusToast` z ukrytym `<span className="sr-only" role="status">` (`SpecInspectorHost.tsx`, `transportShared.tsx`, `ObjectGeometrySpec.tsx`), dzięki czemu wszystkie 18 hostów i 26 miejsc wywołania wyświetla spójne, widoczne i dostępne powiadomienia.

---

## 6. Migracja testów, skryptów smoke/QA i plan weryfikacji

### 6.1. Zmigrowane testy jednostkowe i kontraktowe (Vitest)

| Plik testowy | Zakres zmian |
| --- | --- |
| `src/shared/ui/Toast.test.tsx` *(nowy)* | Testy silnika `toastStore` (TTL, deduplikacja, pauza hover/focus/details/visibility/modal, kolejka maks. 20), `ToastHost` (portal, responsywny limit 3/2, przepełnienie, `Escape`, powrót fokusu, `ariaNotify` vs live regions, supresja modalna). |
| `src/kernel/layout/KernelNotificationBridge.test.tsx` *(zastępuje usunięty `NotificationsSurface.test.tsx`)* | Pełne pokrycie `mesh:topology-rendered`, `resource:load-failed` (`Quantity data unavailable` / `Resource load failed` / `<details class="fm-toast__technical">` / `Log resource:load-failed`), deduplikacji `×2`, trwałości błędów > 5 s, ręcznego zamykania, ogłoszeń `role="status"` / `role="alert"` i odpinania subskrypcji. |
| `src/kernel/commands/CommandFeedbackController.test.ts` | Dodany test potwierdzający rozdzielenie statusu Ribbona od zamykania toastów. |
| `src/modules/inspector/template/InspectorTemplate.toast.test.tsx` *(nowy)* | Weryfikacja domyślnego przekierowania `ctx.notify()` do `toastStore` z inferencją wariantów, poszanowania jawnego `onNotify` i braku martwego `statusToast`. |
| `src/design/styles/designStyles.test.ts` | Migracja testu z `dialog-notifications.css` / `.fm-notifications__toast` na `src/design/styles/toast.css` / `.fm-toast[data-variant="error"]`, `var(--fm-danger)`, `max-block-size:`, `overflow-y: auto;`, `color-mix(in oklab`, `@container fm-toast`, `@starting-style`, `prefers-reduced-motion: no-preference`, `forced-colors: active` oraz `env(safe-area-inset-`. |
| `src/modules/analysis-plots/analysisPlotsSmokeScript.test.ts` | Weryfikacja czystego selektora `.fm-toast[data-variant="error"]` oraz zakazu regresji do `.fm-notifications__toast`. |
| `src/modules/viewport-3d/viewportSmokeProjectionScript.test.ts` | Migracja kontraktu audytu topologii FEM na `article.fm-toast`, `data-variant="error"`, `data-toast-source="resource"` i krzyżową weryfikację względem `src/shared/ui/Toast.tsx`. |

### 6.2. Zmigrowane skrypty browser smoke / QA (`apps/control-room/scripts/`)

Wszystkie 6 skryptów korzysta wyłącznie z jednolitego kontraktu `.fm-toast`:
- `scripts/smoke-inspector.mjs` — odczyt `.fm-toast`, `.fm-toast__title`, `data-variant`, `data-toast-source` zamiast `.fm-notifications__toast` / `data-kind`.
- `scripts/smoke-analysis-plots.mjs` — asercja `.fm-toast[data-variant="error"]:visible`.
- `scripts/smoke-live-charts.mjs` — asercja `.fm-toast[data-variant="error"]:visible`.
- `scripts/audit-viewport-3d-fem-topology-uploads.mjs` — kontrolka wstrzykiwana i `MutationObserver` zmigrowane na `<article class="fm-toast" data-variant="error" data-toast-source="resource">` z `.fm-toast__body`, `.fm-toast__title`, `.fm-toast__description`.
- `scripts/lib/viewport-layout-browser-qa.mjs` — obserwacja `.fm-toast[data-variant="error"]` z filtrem atrybutu `data-variant`.
- `scripts/docker-dev-browser-qa.mjs` — zawężenie obserwatora komendy do `.fm-toast[data-command-id="study.compute-fields"]` z odczytem `data-command-status` oraz `.fm-toast__body`.

### 6.3. Plan weryfikacji

1. **Kontrole statyczne i testy automatyczne (`apps/control-room`, bez kompilacji Rusta):**
   - `pnpm --dir apps/control-room typecheck`
   - `pnpm --dir apps/control-room lint` (`eslint . --max-warnings=0`)
   - `pnpm --dir apps/control-room test` (pełny zestaw Vitest)
   - `pnpm --dir apps/control-room check:architecture-hygiene`
   - `pnpm --dir apps/control-room check:api-hygiene`
   - `pnpm --dir apps/control-room check:design` (z odnotowaniem znanego, niezwiązanego błędu bazowego na `origin/master` w `.fm-button--sm/--md`)
2. **Audyt czystości referencji:** grep na `apps/control-room/src` i `apps/control-room/scripts` potwierdzający **zero** pozostałości po `fm-notifications`, `dialog-notifications` oraz `NotificationsSurface`.
3. **Weryfikacja wizualna i interakcyjna w przeglądarce:**
   - oba motywy Catppuccin: **Mocha (dark)** i **Latte (light)**,
   - szerokości ekranu: `1440 px` (desktop, prawy dolny róg nad paskiem statusu, maks. 3 karty + koordynacja z `.fm-simulation-startup__restore`), `760 px` (próg przełączenia), `375 px` i `320 px` (górny środek, maks. 2 karty, zawijanie akcji przez `@container fm-toast`, brak przepełnienia poziomego),
   - `200% zoom` (WCAG 1.4.4) oraz `prefers-reduced-motion: reduce` i `forced-colors: active`,
   - otwarcie modala Radix / natywnego `<dialog>.showModal()` (supresja w trakcie modala + bezpieczne odtworzenie kolejki po zamknięciu),
   - weryfikacja klawiatury (`Tab` -> karta -> `Escape` zamyka bez ucieczki do powłoki i zwraca fokus) oraz czytnika ekranu (brak duplikatów między `ariaNotify` a live regions).
