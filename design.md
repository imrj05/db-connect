# DB Connect — design system (GPUI)

The interface contract for the native app. It reconciles three sources:

1. **The reference:** eight TablePlus screenshots (data grid, filters, SQL overlay,
   confirmation modal, export sheet, command palette, tabbed tables), checked on
   2026-12-04 against the installed TablePlus — see §17.
2. **The product's own docs:** `db-connect/DESIGN.md` and `db-connect/design-system.md`
   in the Tauri app — the established colours, type scale, and grid rules.
3. **What is built:** `src/theme.rs` and `src/ui/components/` in this repository.

Values marked **†** are approximated from the reference screenshots and still need
visual tuning against a running window. Everything else comes from the existing docs.

## Scope and method

- **Resolved scope:** the whole app shell — window chrome, toolbar, sidebar, data
  grid, sidebar and grid footers, inspector, and the four overlays in the reference.
- **Not covered:** settings, licensing, import/export engines beyond the sheet's
  layout, MongoDB/Redis views.
- **Verified:** the reference screenshots (structure, ordering, labels, states) and
  the two product design docs. **Not verified:** exact pixel values and final colour
  pairs — those need a rendered window and a contrast check.
- **Existing docs found:** `db-connect/DESIGN.md` (271 lines) and
  `db-connect/design-system.md` (92 lines). This repository had none.

## 1. What the reference establishes

| Screen | What it fixes in our system |
|---|---|
| `pg_class` grid | Region order: toolbar → sidebar → filter bar → grid → status bar; grid with gutter, header, 1-based row numbers |
| `reviews` grid | Cell states: selected (a tint), pending edit (amber), search match (red ring), NULL (muted) |
| Filters applied | Filter bar anatomy: enable checkbox, column, operator, value, "Applied", `+`/`−`, `Apply` / `Apply All`; range counter `1-56 of 56 rows` |
| SQL overlay | Floating editor over the grid, line numbers, keyword colouring, `Discard` / `Commit`, `Open in Window` |
| Alert-mode modal | Confirmation previews the exact statements, then `Cancel` / `Send` — no silent execution |
| Export sheet | Two-column sheet: item tree with checkboxes, format tabs, options, filename, `Export…` |
| Command palette | Fuzzy search, icon + name + schema columns, utility rows ("Customize Toolbar") |
| Tabbed tables | Tabs carry table names, active tab underlined; tab strip sits above the grid title |

**Adopted:** the information architecture, density, grid states, and overlay patterns.
**Not adopted:** TablePlus's brand chrome, its icon set, or its per-database colour
identities — DB Connect keeps its own icon set (Heroicons) and environment semantics.

## 2. Principles

1. **Data first.** Chrome is quiet and thin; the grid gets the space and the contrast.
2. **State is never colour alone.** Environment, selection, and unsaved changes always
   carry a label, icon, or shape in addition to hue.
3. **Density with air.** 28px grid rows, 32px list rows, 8px gutters — compact without
   touching 4px gaps between unrelated controls.
4. **Structure by border, not shadow.** One hairline per surface boundary; elevation is
   a scrim behind overlays, never a drop shadow.
5. **Reversible by default.** Destructive work previews its statements and confirms;
   read-only work runs immediately.

## 3. Layout

```
┌──────────────────────────────────────────────────────────────────────────────────────┐
│ traffic lights  [icons]  ┃ env pill: ENV · engine : connection : db : schema.table ┃ [icons] │ 44
├──────────────────────────┬────────────────────────────────────────┬──────────────────┤
│ sidebar                  │ ‹ › breadcrumb (schema.table)      [⫼] │ inspector        │ 28
│  tabs: Items Queries Hist│ tab strip (one tab per open table)     │  Details · …     │ 32
│  search field      [≡]   │ filter bar (n rows, apply controls)    │  field search    │ 28/row
│  tree (Functions,        ├────────────────────────────────────────┤  field · value   │
│        Tables…)          │ grid header                            │  field · value   │ 28
│                          │ gutter │ cells …                       │  …               │ 28/row
├──────────────────────────┼────────────────────────────────────────┤                  │
│ + ▾ │ schema ▾           │ Data Structure Index │ + Row │ 1 of N │ Filters Columns │ 32
└──────────────────────────┴────────────────────────────────────────┴──────────────────┘
```

| Region | Size | Rules |
|---|---|---|
| Window | default 1200×750, minimum 960×600 | Sidebar, grid, and inspector resize; toolbar and footers are fixed |
| Toolbar | 44 | Icon groups left and right; environment pill fills the middle; overflow hides items, never wraps; panel toggles (sidebar, inspector) at the far ends |
| Sidebar | 240 default, 200–360 | Resizable; sections collapse; tree indent 16 per level |
| Sidebar footer | 32 | `+ ▾` (new item) and the schema picker; belongs to the sidebar, not the grid |
| Navigation bar | 28 | Back / forward through visited objects, a breadcrumb of the current object, split-pane toggle at the right |
| Tab strip | 32 | One tab per open table; active tab underlined; scrolls horizontally, never squeezes |
| Filter bar | 28 per row | Grows downward; last row always has `+` |
| Grid header | 28 | Sticky under the filter bar |
| Grid row | 28 | Virtualised; row number gutter is right-aligned, muted |
| Grid footer | 32 | Left: Data / Structure / Index and `+ Row`. Right: count, filters, columns, pagination |
| Inspector | 250 default, hidden until toggled | Resizable; the selected row as a field list with its own search; "No row selected" when empty. Needed once rows are wider than the grid |

There is **no nav rail**: the installed TablePlus has none, and nothing here needs one.
The sidebar starts at the window edge.

**Window chrome.** The title bar is transparent and the toolbar takes its place, as
in TablePlus: the traffic lights sit inside the toolbar's left edge (inset 80px of
toolbar padding), and the toolbar's empty space drags the window.

**Panel toggles.** `⌥⌘S` shows or hides the sidebar and `⌥⌘I` the inspector, each
also a toolbar button at that side. Hiding a panel gives its width to the grid.

### Welcome window

Each main window belongs to one connection, so the app opens to a small separate
window that picks one (780×500, not resizable below 620×412). It has **no title
bar and no header**: the window's own content reaches the top edge, the traffic
lights float over the sidebar at (16, 15), and the top 40px of the window drags
it.

```
┌───────────────────────────┬──────────────────────────────┐
│ ● ● ●                     │                              │
│ 🔍 Search connections      │           [▣ mark]           │
│ LOCAL                      │         DB Connect           │
│   ● shop (SQLite)     SL   │  Pick up a saved connection, │
│     /tmp/shop.db           │      or start a new one.     │
│                            │                              │
│                            │   [ New connection     ⌘N ]  │
│                            │   [ Open recent…  shop   ]   │
│                            │   [ MongoDB… ] [ Redis… ]    │
│ [New]  [Edit]              │                              │
└───────────────────────────┴──────────────────────────────┘
```

- **Left column:** saved connections grouped by environment. Each row is a status
  dot in the environment colour, the name, and the engine. The group heading carries
  the environment word, so colour is never the only signal.
- **Open:** double-click or Enter on a row opens its main window; the welcome window
  stays open for the next one.
- **Connection form:** a sheet over the welcome window with an environment picker
  (local / development / staging / production), and **Test** beside **Connect**.
- **Built:** Welcome searches profiles by name, database, server, or environment.
  **New connection** (⌘N) and **Edit** open the sheet; **Open recent…** uses
  the last saved profile opened, its name shown inside the button. The sheet keeps the existing profile fields,
  TLS selection, credential-store option, Test, Save, and Delete. Esc closes it.
  Import is not built.
- **Workspace ownership:** each distinct target gets its own tabs, selection,
  catalog, and pool. Opening an existing target focuses its window unless the
  selected environment or TLS mode differs. The toolbar and ⇧⌘K bring Welcome back.
- **Environment colours:** local and development share `env_local` (the word tells
  them apart), staging `env_staging`, production `env_prod`. Connected, the
  environment bar starts with the word in that colour; production fills the bar.

### Views inside a tab

| View | Layout |
|---|---|
| **Data** | Filter bar, grid, grid footer (§8) |
| **Structure** | A grid of the table's columns (name, type, nullable, default, foreign key), with primary-key chips and a column search above it; read-only first |
| **Index** | A grid of the table's indexes (name, algorithm, unique, columns, condition, include, storage, comment), with an index search above it; read-only first |
| **DDL** | The table's CREATE script, highlighted and numbered, with Copy and the planner's row estimate along the bottom |
| **SQL query** | Editor above, results grid below, draggable divider between them (§15). `⌘↵` runs the statement under the caret, `⇧⌘↵` runs all; several result sets become tabs in the bottom pane |

Data, Structure and Index are the grid footer's segmented control, and DDL sits
beside it. Checks and Triggers open as panels under Index and Structure without
hiding the pane they belong to; a SQL query is its own tab in the tab strip.

## 4. Colour

The palette is coss UI's (<https://coss.com/ui/docs>): monochrome neutrals, with the
primary action near-black on light and near-white on dark. Hue is reserved for status —
green owns local/connected, amber owns staging and unsaved changes, red owns production
and destruction. The *semantics* are still the app's own.

| Token | Light | Dark | Role |
|---|---|---|---|
| `canvas` | `#FFFFFF` | `#141414` | Window base (coss `--background`) |
| `surface` | `#FFFFFF` | `#171717` | Panels, popovers, grid (coss `--card`) |
| `surface_muted` | `#F5F5F5` | `#1D1D1D` | Toolbar, grid header, footers (coss `--muted`) |
| `raised` | `#FFFFFF` | `#262626` | A control lifted off a `surface_muted` track (segmented tabs) |
| `border` | `#EBEBEB` | `#222222` | Structural hairline (coss `--border`) |
| `border_subtle` | `#F2F2F2` | `#1E1E1E` | Cell dividers inside a surface |
| `border_input` | `#E4E4E4` | `#272727` | Fields and selects (coss `--input`) |
| `text` | `#262626` | `#F5F5F5` | Primary text and data (coss `--foreground`) |
| `text_muted` | `#686868` | `#818181` | Labels, headers, inactive (coss `--muted-foreground`) |
| `text_subtle` | `#9C9C9C` | `#6B6B6B` | Tertiary, placeholders |
| `hover` | `#F3F3F3` | `#232323` | Hover fill (coss `--accent`) |
| `accent` | `#262626` | `#F5F5F5` | Primary button and focus border (coss `--primary`) |
| `accent_hover` | `#3D3D3D` | `#F0F0F0` | Hover of the above |
| `accent_text` | `#FAFAFA` | `#262626` | Text on `accent` |
| `selection_muted` | `#F0F0F0` | `#272727` | Selected row, active cell, highlighted menu row |
| `danger` | `#C10007` | `#FF6467` | Error text and destructive icons (coss `--destructive-foreground`) |
| `danger_solid` | `#FB2C36` | `#FB414A` | Fill of a destructive button (coss `--destructive`) |
| `env_local` | `#00BC7D` | `#00BC7D` | Local environment, connected (coss `success`) |
| `env_staging` | `#FE9A00` | `#FE9A00` | Staging environment, unsaved changes (coss `warning`) |
| `env_prod` | `#FB2C36` | `#FB414A` | Production environment (coss `destructive`) |
| `cell_dirty_bg` | `#FFF3E0` | `#2A2418` | Pending edit background |
| `cell_match` | `#FE9A00` | `#FE9A00` | Search match ring |
| `overlay_scrim` | `#0A0A0A` @40% | `#000000` @60% | Behind modals and sheets |
| `sidebar` | `#FAFAFA` | `#111111` | Sidebar (coss `--sidebar`) |
| `code_keyword` | `#D73A49` | `#F97583` | SQL keywords, from the GitHub theme coss highlights with |
| `code_string` | `#032F62` | `#9ECBFF` | SQL string literals, same source |

Rules:

- **Contrast:** body and control text ≥ 4.5:1; borders and icons ≥ 3:1. `danger` is the
  darker red-700 exactly for that reason, while destructive *fills* use `danger_solid`.
- **Environment pill:** always text + colour — `LOCAL`, `STAGING`, `PROD` — and its
  colour is inherited by the primary CTA when the environment is not local. It also
  names where you are (`schema.table`), as TablePlus's does. TablePlus shows no
  environment word at all, only the fill colour; ours keeps the word on purpose.
- **Selection:** one tint, `selection_muted`, for a selected row, the active cell and a
  highlighted menu row — coss never fills a row with the primary colour. The active cell
  adds a 1px inner ring of `accent`.
- **NULL** is `text_muted`, italic — never an empty-looking cell.
- **Type icons** (table, view, function) may use category hues from the reference:
  table `accent`, view `#8B5CF6`†, function `#F97316`† — decorative only, never status.

### Resolved in `src/theme.rs`

The palette follows coss UI rather than shadcn's blue: `accent` is neutral-800 on light
and neutral-100 on dark, so a primary button is near-black in light and near-white in
dark, and `accent_text` inverts with it. Hue survives only where it means something —
`env_local`, `env_staging`, `env_prod`, `danger` and the syntax colours. Everything
else is a step of neutral, which is what makes the surface hierarchy read as coss's.
Two tokens exist because one role needed two colours: `border_input` (fields sit a shade
stronger than `border`) and `danger_solid` (a destructive *fill* is red-500 while
destructive *text* is red-700, so error text keeps its contrast).

## 5. Typography

| Role | Size / weight | Font | Use |
|---|---|---|---|
| Page title | 22–28 / 600 | UI | Screen headings |
| Section label | 11 / 600, 0.06em, uppercase | UI | Sidebar sections, filter labels |
| Control text | 12 / 500 | UI | Buttons, tabs, selects |
| Body | 13 / 500 | UI | Nav items, dialog copy |
| Data cell | 13 / 400 | **Mono** | Every value from the database |
| SQL | 13 / 400 | **Mono** | Editor, statement previews |
| Metadata | 10–11 / 400 | UI | Counters, timestamps, connection detail |
| Table header | 11 / 600, 0.06em, uppercase | UI | Column names |

Rules: sentence case everywhere except section labels and environment badges; data is
always monospace; hierarchy comes from weight and colour before size.

**Font status:** the product docs specify Space Grotesk (UI) and JetBrains Mono (data);
coss uses Cal Sans and Paper Mono. GPUI only renders fonts it has loaded, so the app
keeps the platform UI font and Menlo for data (Settings > Fonts & Themes picks the mono
face). Bundling any of those families would change every metric at once; the coss *look*
here comes from colour, radius and borders, not from its typeface.

## 6. Space, size, radius

- **Spacing:** 4px base — 4, 8, 12, 16, 24, 32. No other gaps.
- **Control heights:** `sm` 24, `md` 28, `lg` 32.
- **Radius:** from coss's `--radius` scale, one step tighter for a desktop app —
  6 (`RADIUS_SM`: rows, chips, checkboxes), 8 (`RADIUS_MD`: buttons, inputs, selects),
  10 (`RADIUS_LG`: panels, popovers, menus, tooltips), 12 (`RADIUS_XL`: modals, sheets,
  cards, the cell viewer). They live in `src/theme.rs` as `RADIUS_*`.
- **Borders:** 1px everywhere; selected cells add a 1px inner ring, not a second border.
- **Elevation:** scrim only. No drop shadows in-app.

## 7. Components

| Component | Anatomy | States | Notes |
|---|---|---|---|
| Toolbar | `[panel toggle] [icons] [env pill] [icons] [panel toggles]` | default / compact | Never wraps; overflow menu; actions that do not apply are disabled, not hidden |
| Env pill | dot + `ENV` + `PostgreSQL 18.4 : connection : db : schema.table` | local / staging / prod | Fills the toolbar's middle; text always present; mono |
| Navigation bar | `‹ ›` + breadcrumb + split toggle | idle / can't go back / can't go forward | Back/forward through visited tables (`⌘[` / `⌘]`); a visit is opening from the sidebar or clicking a tab; going back to a closed table reopens it; 100 entries. Built 2026-12-04 without the split toggle |
| Sidebar tabs | `Items · Queries · History` | active / inactive | 32px, underline on active (TablePlus uses a filled pill; we keep the underline to match every other tab strip here) |
| Inspector | tabs + field search + field/value list | empty / row / no match / multiple rows | "No row selected" when empty; values mono, in full with line breaks (cut at 20,000 chars); search matches field names; clicking a field selects its cell. Built 2026-12-04; multiple rows 2026-12-05: with two or more rows selected the header says "3 rows", a value they share is shown, and a field where they differ reads "Multiple values · 3 distinct" (NULL counts as a value) |
| Search field | magnifier + input + filter icon | idle / focus / filled | `⌘F` focuses |
| Tree row | chevron + type icon + name | idle / hover / selected / expanded | 28px; indent 16/level |
| Filter row | checkbox + column + operator + value + `−` `+` + `Applied` / `Apply` | enabled / disabled / applied / invalid | Invalid value: the server's message in `danger` under the rows, rows kept. Built 2026-12-04: every row has `+` (adds below it); one Apply for all rows instead of Apply / Apply All; dropdowns close on a click outside (no Esc yet) |
| Grid cell | text or NULL | idle / hover / selected / active / dirty / match | See §8 |
| Sidebar footer | `+ ▾` + schema picker | idle / open | Lives under the sidebar only |
| Grid footer | actions left, counts and pagination right | idle / filtered / loading | `1 of 1,032 rows selected`; lives under the grid only |
| Button | label | primary / secondary / ghost / destructive / disabled | 28px `md`, 24px `sm`; tab stop when enabled; Enter/Space click; focus ring from the keyboard only |
| Text field | label? + input | idle / focus / invalid / disabled | 28px; focus ring 2px `accent` @60%; right-click menu (Undo, Redo, Cut, Copy, Paste, Select All); drag selected text within or between fields, a drop caret shows where it lands |
| Context menu | items with shortcut hints, separators | item: idle / highlighted / disabled | 200px wide, 24px rows; highlighted row is a `selection_muted` fill with `text`; border, no shadow (§6); opens at the pointer and flips at window edges; ↑↓ Enter Esc |
| Select | value + chevron | idle / open / disabled | Keyboard: ↑↓ to move, Enter to pick |
| Checkbox | 14px box | unchecked / checked / mixed / disabled | Label is the hit target |
| Segmented tabs | `Data · Structure · Index` | active / inactive | Active: accent text + 2px underline |
| Badge / status dot | dot + label | success / warning / danger / neutral | Never colour alone |
| Modal | header, body, footer | sm / md / lg | Scrim, focus trapped, `Esc` cancels |
| New table | name + schema, then a row per column (name, type, Not null, Key, default), the statement it becomes, `+ Column` | invalid / valid / creating | Opened by `+` in the sidebar footer, for the tree's chosen schema; `Create table…` confirms the exact `CREATE TABLE` before it runs (§2); a failure keeps the definition on screen |
| Sheet | two columns, header, footer | md / lg | `Export…`, `Import…` |
| Command palette | query + result rows + footer hint | empty / results / loading | `⌘P`; fuzzy; icon + name + context; actions listed beside objects; shortcut hint right-aligned on each row |

All icon-only controls need an accessible name (`IconButton` label, tooltip for
sighted users). All controls keep a visible focus ring — never `outline: none`.

## 8. Data grid

- **Gutter:** row numbers, 1-based, right-aligned, `metadata` size, `text_subtle`.
- **Header:** type icon (key/type), column name in sentence case, hairline separator;
  sort indicator replaces the left icon, never shifts the label.
- **Rows:** 28px, `border_subtle` divider, no zebra striping. This is a deliberate
  departure: the installed TablePlus stripes alternate rows (about 26px each). We
  don't, because striping plus selection plus dirty cells is three background signals
  at once; the divider carries row rhythm instead.
- **States:**
  - hover: `surface_muted`
  - selected row: `selection_muted` + 2px left `accent` bar
  - selected cell: `selection_muted`, with the row's tint behind it
  - active cell (focused, single): 1px inner `accent` ring over `selection_muted`
  - dirty cell: `cell_dirty_bg` + 1px `env_staging` ring, plus an "edited" mark in the
    cell corner so the state survives colour-blindness
  - search match: 1px `cell_match` ring, not a fill
- **Values:** mono 13px; NULL italic muted; long values truncate with an ellipsis and
  reveal the full value on hover/selection — never a dead end.
- **Footer:** `1 of N rows selected`, page controls, and the result cap notice when
  truncated (`Showing first 1,000 rows`).
- **Empty / loading / error:** keep header and column widths; empty says what to do
  ("No rows match these filters — Clear filters"), loading keeps row rhythm with
  skeleton bars, error shows the message and a retry action.
- **Built (2026-12-04), read-only:** the first 1,000 rows, values as the server's
  text form (`::text`), column width from the header and the first 200 values
  (72–320px), a key icon on primary-key columns, click to select a cell, `↑↓←→`,
  `⌘↑` / `⌘↓` for the first / last row, `⌘C` copies the value (NULL copies as
  nothing). Since 2026-12-05 the arrows also scroll sideways, as little as
  needed, to keep the selected cell in view (a column wider than the view shows
  its left edge; the first column brings the row numbers back), in table tabs
  and query results alike.
- **Row selection and copy (2026-12-05):** `Space` (or `⌘`-click) selects the
  current row and again unselects it; selected rows take the selected-row tint
  and the 2px accent bar, and the footer says "3 of 120 rows selected". `⌘⇧C`
  copies them as CSV with a header line (the current row when none are selected);
  `⌘C` copies them tab-separated, without a header, for a spreadsheet. NULL is an
  empty field and empty text is `""`. `Esc` clears them once the cell viewer is
  closed; new rows clear them too. Also "Copy Rows as CSV" in the palette.
- **Table sorting and paging (2026-12-05):** click or focus a header and press
  Enter to sort by PostgreSQL's native values (NULLs last); repeat to reverse.
  The footer shows the page, row count or selection, and Prev/Next for scans
  covered by a primary key. Row numbers are page-local. Filters and sorts
  return to page 1; a failed load leaves the last page visible. SQL results
  keep their original cap and non-sortable headers.
- **Column resizing (2026-12-05):** a 6px handle on each header's right edge
  (resize cursor, `selection_muted` on hover, `text_subtle` while dragging) drags the
  width between 40 and 1,200px; a double-click fits the column to its header and
  sampled values, past the 320px default cap. `⌥⌘←` / `⌥⌘→` step 16px and `⌥⌘0`
  fits, on the selected cell's column or the focused header's. A press on the
  handle never sorts. Widths are kept by column name for the grid's life (new
  pages, sorts, filters, reruns). A table's widths are saved per database and
  table in `workspace.json` when a resize finishes and applied when the table
  opens again, across launches; the 200 most recently resized tables per
  database are kept. SQL result widths aren't saved: their columns change with
  each query.
- **Not yet:** full value on hover, horizontal cell scroll-into-view.
- **Editing:** cell enters edit on double-click or Enter; `Esc` reverts, `Enter`/`Tab`
  commits locally; nothing reaches the server until `Commit`.
- **Pending changes:** with any local edit, a 32px bar sits above the grid footer:
  `3 changes · Review · Discard · Commit` (`⌘S` commits). **Review** opens the exact
  SQL that will run, in the confirmation modal of §9. The tab shows the unsaved dot.
- **Cell viewer:** `⌘Y` on a JSON or long text cell opens a popover anchored to the
  cell with the value pretty-printed in mono, scrollable, with **Copy**. `Esc` or
  `⌘Y` again closes it. (`⌘Y` is Quick Look's other key in Finder; `Space` already
  toggles row selection here.)
  **Built 2026-12-05** for every cell, not only JSON and long text: `⌘Y`, a
  double-click, or "Show Cell Value" in the palette. A 480px popover under the
  cell (snapped inside the window), heading `column  type · JSON · 12 lines ·
  1,234 characters`, **Copy** and a close button, then the value in 12px mono,
  wrapping, scrolling past 320px. JSON (a `json`/`jsonb` column, or text that
  parses as an object or array) is pretty-printed in the server's key order.
  Values past 20,000 characters are cut with a note; Copy copies the full value.
  NULL says so, with Copy off. It follows the selection like Quick Look, takes
  no focus (the arrows keep moving cells), and closes on new rows. It shows
  while its row is on screen.

## 9. Overlays

- **SQL editor:** floating panel over the grid, line numbers, keyword colours by
  safety (read = `env_brand`-tinted, write = `env_staging`, destructive = `env_prod`),
  `Discard` and `Commit` in the footer, `Open in Window` for a long session.
- **Confirmation:** states the exact statements, names the environment, and uses a verb
  on the button (`Send`, `Delete 3 rows`) — never "OK".
  **Built 2026-12-05** (`src/ui/confirm.rs`): 480 wide, 96px from the top over a
  20% dim; a 13/600 title, a 12px muted message, the statements in a Menlo box
  (scrolls past 220px), then `Cancel` and the `danger` verb button, right-aligned.
  Used for held writes ("Run on billing"), Clear history ("Clear 3 runs"), and
  deleting a saved query or a connection. The modal itself takes focus, not a
  button, so a stray Enter does nothing; Tab cycles Cancel → verb inside it; Esc
  cancels and focus returns to where it was.
- **Export sheet:** item tree with tri-state checkboxes, format tabs (CSV/JSON/SQL/XLSX),
  options, filename, `Export…`.
  **Built 2026-12-05** (`src/ui/export_sheet.rs`, writers in `src/export.rs`):
  760×480, 56px from the top over a 12% dim, opened by `⇧⌘E`, the toolbar's
  `arrow-up-tray`, or the palette. Left (280px): **Current view** (the front
  table with its filters and sort, or all rows fetched by a query) above the
  **Tables** tree: schemas with a chevron, a tri-state `Checkbox` and "2 of 9",
  tables indented. Ticking in the tree leaves Current view. Right: format tabs as
  a segmented control, then that format's options (header row, separator and
  NULL word for CSV; one key per line for JSON; rows per `INSERT` for SQL; header
  for XLSX) with a short note on what the file holds. Footer: what goes where
  ("public.orders to orders.csv"), Cancel, `Export…`. The filename is the save
  panel's, which suggests `<table>.<ext>` or `<database>.<ext>`; several tables
  as CSV pick a folder instead. While it runs the sheet shows the table, its
  position, and a live row count with Cancel (Esc does the same); then
  "Exported 12,345 rows from 3 tables", where, rows XLSX left out, Show in
  Finder and Done. Failures name the table and say nothing was saved.
- **Palette:** fuzzy query, grouped results (tables, queries, actions), each row shows
  icon + name + context and, for actions, its shortcut right-aligned in `text_muted`
  (TablePlus prints it in uppercase orange; ours stays neutral so orange keeps meaning
  staging); `↑↓` moves, `Enter` opens, `Esc` closes. About 560px wide, rows about 34px.
  Built 2026-12-04 (`src/ui/palette/`): 72px from the top, 10 rows before it
  scrolls, group headers 11px `text_subtle`, table names and context in mono,
  matched letters bold, a footer of key hints; ↑↓ wrap; a click outside or `⌘P`
  closes it and focus returns where it was. Only actions that apply now are listed.
  A magnifying glass in the toolbar opens it, so it isn't keyboard-only.

## 10. States and feedback

| State | Where | Requirement |
|---|---|---|
| Loading | grid, tree, connect | Preserve layout; label what is loading |
| Empty | grid, tree, sidebar | Title + next action, not just "0 rows" |
| Error | connection, query, tree | Human sentence first, detail second, recovery named |
| Disabled | buttons, inputs | `text_subtle` on `surface_muted`; keep tooltip explaining why |
| Unsaved | tab, cell, row | Dot on the tab, amber cell, count in the grid footer |
| Busy | query running | Running status in the footer and `Cancel` (`⌘.`) in the run bar — the window stays interactive |

### Production safety

A connection tagged production is guarded by default, beyond what TablePlus does:

- It opens **read-only**. A lock button in the toolbar unlocks writes for this window
  only, and the environment bar says `READ-ONLY` until then.
- The environment bar uses `env_prod` across its full width.
- Every write button names its target: `Commit to billing`, `Delete 3 rows from
  billing`.
- Staging gets the confirmation modal but not the read-only start; local and
  development get neither.

**Built 2026-12-05** for the SQL editor (table browsing is read-only everywhere).
Production shows `READ-ONLY` or `WRITES UNLOCKED` in the bar, next to the
environment word; the toolbar lock (Heroicons `lock-closed` / `lock-open`, active
when open) and the palette toggle it, per window, never saved. Guarded runs start
in a `READ ONLY` transaction; a statement PostgreSQL refuses as a write (`25006`)
stops the run. Locked, the results area says so and names the way out. Otherwise
the confirmation modal of §9 asks: "Statement 2 of 3 writes to billing", why it
asks, every statement left to run, then **Cancel** and **Run on billing** (the
`danger` button). Cancel leaves the tab saying "Not run. Nothing was written."
Locking the window while it asks withdraws it. A write confirmed or run on local/dev commits per
statement, and the run bar says "3 rows changed".

## 11. Keyboard

Proposed map; every action below must also exist as a visible control.

| Keys | Action |
|---|---|
| `⌘P` | Command palette ("Open anything") |
| `⌘K` | Open database (as in TablePlus). Built 2026-12-05: the palette lists the server's databases (`pg_database`, connectable, no templates), "This window" on the current one; Enter opens one in its own window with the same credentials, TLS and environment, or focuses the window it's open in. "Opening analytics…" and errors show in the list. Visible control: the database name in the sidebar footer |
| `⌘⇧K` | Open connection (as in TablePlus) |
| `⌘.` | Cancel running queries (as in TablePlus) |
| `⌘F` | Filter bar focus |
| `⌘↵` | Run / apply |
| `↵` in a form field | Submit the form (Connect in the connection form) |
| `Esc` | Close overlay, cancel edit |
| `↑ ↓ ← →` | Move between cells |
| `Tab` / `⇧Tab` | Next / previous cell in the grid; next / previous control elsewhere (built for text fields) |
| `⌘C` | Copy cell, or the selection |
| `Space` | Toggle row selection |
| `⌘⇧C` | Copy selection as CSV |
| `⌘T` / `⌘W` | New SQL query tab / close the tab in front |
| `⌘↵` / `⇧⌘↵` | Run the selection or the statement under the caret / run every statement |
| `⌘[` / `⌘]` | Back / forward through visited tables |
| `⌥⌘S` / `⌥⌘I` | Show or hide the sidebar / inspector |
| `⌘S` | Commit pending changes (grid); save the query (query tab) |
| `⌘Y` | Open the cell viewer |

## 12. Accessibility requirements

- Icon-only controls carry a name; the tooltip is not the name.
- Focus is always visible: 2px `accent` ring at 60% with 2px offset.
- Environment, connection, dirty, and error states pair colour with text or icon.
- Text ≥ 4.5:1, UI ≥ 3:1, including muted text on `surface_muted`.
- Every pointer action has a keyboard path; focus order follows the visual order.
- Grid cells are reachable by keyboard and announce column + value.
- Layout survives 200% text scaling: toolbar and footers may compress, never clip.
- Motion respects the platform reduce-motion setting (§13).

## 13. Motion

- Structural changes are instant: region resizes, tab switches, row selection.
- Overlays: 120ms fade + 4px rise, ease-out; 90ms fade-out.
- Hover: 80ms background change.
- No animation on data updates; no spinner longer than 300ms without text.
- Under reduce-motion: all durations 0, state changes remain identifiable by colour,
  icon, or label.

## 14. Implementation map

**Exists** — `src/theme.rs` (the colour tokens of §4, plus `selection_muted` for
selected list rows and `focus_ring`), `Panel`, `Button` (28px, tab stop, outer focus ring), `EmptyState`,
`ListRow` (28px, canvas + sidebar tones, leading icon, inline detail), `TextField`
(28px, masked, outer focus ring, caret/selection/clipboard/IME via GPUI's input
handler; editing rules in `text_edit.rs`), and the Heroicons asset source in `src/icons.rs`.

**Token gaps** — font roles and the spacing/size/radius scales above are still
literals in each component, not named tokens. Section-label tracking (0.06em) is not
applied: GPUI 0.2.2 has no letter-spacing style.

**Shell (built 2026-12-04)** — `src/ui/workspace.rs` draws the toolbar, environment
bar, navigation bar, tab strip (`src/ui/tabs.rs`), grid footer, and inspector;
`src/ui/sidebar.rs` the sidebar tabs and footer; `IconButton` the icon-only controls,
with a tooltip carrying its name. Sizes match §3. Sidebar and inspector widths
are saved; drag their inner edge or focus it with Tab and use the arrow keys.

**Data grid (built 2026-12-04)** — `src/ui/grid/`: `model.rs` holds the rules
(widths, movement, display text, footer wording) and `view.rs` the virtualised view;
rows come from `Connection::rows` in `src/db/rows.rs`.

**Component gaps** — `SearchField`, `Select`, `Checkbox`,
`SegmentedControl` (the grid footer's is static), `Badge`, and generic
`Modal` / `Sheet` primitives. Welcome has a connection-specific sheet.

**Order of work** — ~~shell~~ → ~~grid~~ (read-only,
virtualised) → ~~inspector~~ → ~~filter bar~~ → ~~tabs and navigation bar~~ → ~~SQL editor~~ → ~~completion~~ → overlays
(~~confirm~~, ~~palette~~, ~~export~~).

## 15. SQL editor and completion

**Built 2026-12-04:** query tabs (⌘T or `+`), the editor with gutter, colours, and
caret readout, Run current / Run all, execution per statement (writes guarded by environment, §10), results in
the shared grid, errors with the statement number, and the completion popup below
(rows 24px, 380px wide, a letter mark for columns `c`, functions `ƒ`, and keywords
`k`; odd names inserted quoted). **Built 2026-12-05:** Cancel in the run bar and
`⌘.` (Ctrl+. outside macOS); the 30s server timeout still applies per statement.
**Not yet:** the draggable editor divider (the editor takes 40% of the tab),
result tabs for several result sets (the last one with rows is shown), and a
right-click menu in the editor.

**Editor** (reference: the `SQL Query` tab): one tab per query, closable; line-number
gutter; mono 13px on `surface`; keywords and functions in `accent`, strings in the
`env_prod`-family red, numbers muted, comments `text_subtle`; a caret readout
(`line 14, column 32`) at 11px `text_muted`; a split **Run Current ⌘↩** button whose
chevron offers other run modes.

**Completion popup** — anchored under the caret, above the results:

| Property | Value |
|---|---|
| Width | 360–420, grows to the longest row up to that cap |
| Max rows | 7 visible, then scrolls |
| Row | 16px icon · label (12px) · right-aligned detail (11px `text_muted`) |
| Detail | `int4`/`numeric`/`timestamptz` for columns; schema for tables |
| Icons | key for a primary-key column, grid for `*`, column mark, table mark |
| Selected row | `accent` background, `selection_text` label; selection is also announced |
| Order | `*` first when a table is qualified, then prefix matches, columns before tables before functions before keywords |

Behaviour: opens on typing an identifier character or `.`; typing filters in place;
`↑`/`↓` move, `Tab`/`Enter` accept, `Esc` dismisses and leaves the caret alone; a
click accepts. No popup inside a string literal or a line comment. Scope is read from
the whole statement, so `select p.` finds `products p` written further down. Without
loaded metadata the popup offers only functions and keywords — a partial state, not an
error.

A table outside the connection's search path is inserted with its schema
(`sales.orders`), so accepting a suggestion always writes a name PostgreSQL finds;
`from sales.` lists that schema's tables by name.

Rules the engine already enforces (`src/sql/completion.rs`): 50-suggestion cap,
case-insensitive prefix ranking, one suggestion per column name when several tables are
in scope, and `*` only for a qualified table.

**Query history.** By default, each run is recorded with its text, connection,
database, duration, row count, and outcome. Turning off **Settings > Security >
Record query history** stops new entries without clearing history or disabling
drafts. The sidebar's History tab lists recorded runs newest first;
Enter re-opens one in a new SQL tab, and nothing re-runs without `⌘↵`.

| Part | Spec |
|---|---|
| Scope | runs on the connected server and database only; "Not connected" otherwise |
| Header | count (`12 queries`, 11px muted) on the left, `Clear` on the right |
| Row | 44px, 8px side padding, 4px radius; SQL's first non-blank line in mono 12px, then `1,000 rows · 12 ms · 5 min ago` at 11px |
| Failed run | the second line starts `Failed`, in `danger`: the word carries it, not the colour |
| Selected | `selection_muted` while the list has focus, `sidebar_hover` when it doesn't |
| Keys | ↑ ↓ move, Enter opens; a double click opens; a click selects and focuses |
| Storage | one JSON line per run in the app's data folder, newest 500 kept |

**Query drafts.** A query tab's text outlives the window. It is saved after a
half-second pause in typing, when tabs open or close, on disconnect, and on quit.
Connecting to the same server and database reopens those tabs with their numbers
and text. They don't run, and the editor isn't focused, so a keystroke can't land in
a restored tab by surprise. Drafts are per server and database; a blank tab isn't
one; closing a tab discards its draft, the same as closing an unsaved editor
buffer without a file. Saved queries (the Queries tab) are the place for SQL meant to
be kept.

**Workspace restore.** The app reopens as it was left, without doing anything on
its own.

| Part | Spec |
|---|---|
| Window | same place and size, or maximized, if most of it (≥100×100 points) lands on a connected display — shrunk to fit, pulled onto it if hanging off; otherwise 1200×750 centred. Full screen comes back windowed |
| Panels | sidebar and inspector shown or hidden as left; same sidebar tab |
| Tabs | per server and database: tables and queries in strip order, same tab in front, restored on connect |
| Safety | never connects by itself; no query runs; only the front table reads rows, the rest when first shown |
| Gone since | a dropped table's tab shows the server's error with `Try again`; a blank query tab isn't restored |

**Saved queries.** `⌘S` in a query tab saves it; the first save asks for a name.

| Part | Spec |
|---|---|
| Name field | in the run bar after the run buttons, 240px, pre-filled from the SQL's first line (≤40 characters); `Save` and `Cancel` beside it; Enter saves, Esc cancels |
| Saved tab | titled by the saved name; amber dot when the text differs from what was saved, with `Edited` (11px muted) after the name in the run bar, so the state isn't colour alone |
| Rename | click the name in the run bar |
| Queries tab | this server and database's saved queries by name: name (12px medium) over the SQL's first line (11px mono), 44px rows; header with the count, `Open`, `Delete` |
| Open | double-click, Enter, or `Open`; reuses the tab the query is already open in |
| Delete | two presses: `Delete`, then `Confirm delete`; an open tab keeps its text, unsaved |
| Storage | `saved_queries.json` in the app's data folder; drafts remember a tab's saved query |

**EXPLAIN.** A result from `EXPLAIN (FORMAT JSON)` renders as a plan tree instead of
text: one row per node with its type, relation, estimated rows, and a bar for its
share of total cost (actual time too with `ANALYZE`). The slowest node is marked with
an icon and a label, not colour alone. A toggle shows the raw text.

## 16. Open decisions

1. ~~Chrome tone.~~ **Decided:** light-first; the dark theme will come later from the
   same tokens.
2. ~~Accent.~~ **Decided:** coss UI's monochrome primary (neutral-800 on light, neutral-100
   on dark) for primary/selection; green is `env_local`, and hue is status only.
3. **Fonts.** Bundle Space Grotesk + JetBrains Mono (needed for the monospace data
   rule) or adopt the system stack and drop the product font spec. **Recommended:**
   the system UI font for chrome, with only JetBrains Mono bundled for data. One font
   instead of two keeps the binary smaller, and chrome then matches the platform.
4. **Grid density.** 28px rows per the reference, versus the old doc's 32px. The
   recommendation is 28 for the grid and 32 for list rows. (The installed TablePlus
   uses about 26.)
5. **Monospace beyond the grid.** TablePlus also sets the sidebar tree and the
   environment pill in monospace, so every database name reads as data. The pill is
   mono here already; the tree is open. **Recommended:** mono, so a table name reads
   the same in the tree, the breadcrumb, and a query.
6. **Toolbar material.** TablePlus's toolbar groups sit in macOS 26 glass capsules,
   which AppKit draws for free. GPUI draws everything itself, so matching that look is
   real work; the default is flat icon groups on `surface_muted`. **Recommended:**
   flat. Drawing glass in GPUI costs a lot for little gain.

## 17. Checked against the installed TablePlus (2026-12-04)

Looked at the installed TablePlus, dark theme, connected to `db_connect_test`: the main
window, the Navigate and Connection menus, and the Open Anything palette. Sizes are
measured from screenshots, so treat them as ±2px. The changes above came from this.

| Area | TablePlus | Effect on this spec |
|---|---|---|
| Palette shortcut | ⌘K opens a database; the palette is separate | §11: palette moved to ⌘P, ⌘K kept for open database |
| Row striping | Alternate rows striped | §8: kept unstriped, reason corrected |
| Nav rail | None | §3: removed |
| Bottom bar | `+ ▾` and schema picker are the sidebar's footer | §3, §7: split into sidebar footer and grid footer |
| Under the toolbar | Back / forward, breadcrumb, split-pane toggle | §3, §7: navigation bar added |
| Right side | Inspector with Details and Assistant tabs, toggled from the toolbar | §3, §7: inspector added (Details only) |
| Environment pill | Full-width coloured bar, mono, no environment word, includes `schema.table` | §4, §7: location added; environment word kept |
| Sidebar tabs | Filled pill switch | §7: underline kept, noted as a choice |
| Tree font | Monospace | §16: open decision 5 |

**Seen but not adopted:** the AI Assistant tab, MCP Server / MCP Activity, Metrics
Board, Diagram, Database User Management, workspaces, and split panes. None belong
before Phase 4; revisit them with the roadmap.

**Not checked:** the grid with rows, selection, dirty cells, the filter bar, the SQL
editor, and the confirmation modal. The test database's `public` schema is empty and
the schema picker could not be switched without taking over the screen. §1's
screenshots remain the only source for those, and §8 and §9 are unverified against
the installed version.
