# DB Connect — design system (GPUI)

The interface contract for the native app. It reconciles three sources:

1. **The reference:** eight TablePlus screenshots (data grid, filters, SQL overlay,
   confirmation modal, export sheet, command palette, tabbed tables).
2. **The product's own docs:** `db-connect/DESIGN.md` and `db-connect/design-system.md`
   in the Tauri app — the established colours, type scale, and grid rules.
3. **What is built:** `src/theme.rs` and `src/ui/components/` in this repository.

Values marked **†** are approximated from the reference screenshots and still need
visual tuning against a running window. Everything else comes from the existing docs.

## Scope and method

- **Resolved scope:** the whole app shell — window chrome, toolbar, sidebar, data
  grid, status bar, and the four overlays in the reference.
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
| `reviews` grid | Cell states: selected (solid blue), pending edit (amber), search match (red ring), NULL (muted) |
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
┌──────────────────────────────────────────────────────────────────────────────┐
│ traffic lights   tab strip (tables)                      toolbar icons       │ 44
├────┬──────────────────────────────┬──────────────────────────────────────────┤
│rail│ sidebar                      │ table title (centred in tab strip)       │ 32
│ 56 │  tabs: Items Queries History │ filter bar (n rows, apply controls)      │ 28/row
│    │  search field                ├──────────────────────────────────────────┤
│    │  tree (Functions, Tables…)   │ grid header                              │ 28
│    │                              │ gutter │ cells …                        │ 28/row
├────┴──────────────────────────────┴──────────────────────────────────────────┤
│ + ▾ │ schema ▾ │ Data Structure Index │ + Row │ 1 of 1,032 │ Filters Columns │ 32
└──────────────────────────────────────────────────────────────────────────────┘
```

| Region | Size | Rules |
|---|---|---|
| Window | default 1200×750, minimum 960×600 | Sidebar and grid resize; toolbar and status bar are fixed |
| Toolbar | 44 | Connection pill centred-left; icons right-aligned; overflow hides items, never wraps |
| Nav rail | 56 | Icon-only targets ≥ 28px; active item has a filled left indicator |
| Sidebar | 240 default, 200–360 | Resizable; sections collapse; tree indent 16 per level |
| Tab strip | 32 | One tab per open table; active tab underlined; scrolls horizontally, never squeezes |
| Filter bar | 28 per row | Grows downward; last row always has `+` |
| Grid header | 28 | Sticky under the filter bar |
| Grid row | 28 | Virtualised; row number gutter is right-aligned, muted |
| Status bar | 32 | Left: actions and selectors. Right: filters, columns, pagination |

## 4. Colour

Semantics are the authority; the reference decides the *feel*. Blue owns selection and
primary action, green owns local/connected, amber owns staging and unsaved changes, red
owns production and destruction.

| Token | Light | Dark | Role |
|---|---|---|---|
| `canvas` | `#F9F9FB` | `#1A1E26` | Window base |
| `surface` | `#FFFFFF` | `#252A34` | Grid, panels, sidebar |
| `surface_muted` | `#F2F3F6` | `#2C3240` | Toolbar, grid header, status bar |
| `border` | `#D5D8DE` | `#464B57` @65% | Structural hairline |
| `border_subtle` | `#E4E6EA` | `#464B57` @30% | Cell dividers |
| `text` | `#1C2230` | `#DCE0E5` | Primary text and data |
| `text_muted` | `#6B7280` | `#A9AFBC` | Labels, headers, inactive |
| `text_subtle` | `#9AA1AD` | `#6E7583` | Tertiary, placeholders |
| `accent` | `#2F7CF6`† | `#74ADE8` | Primary button, selection, focus |
| `accent_hover` | `#1F6AE8`† | `#8FBBEC` | Hover of the above |
| `accent_text` | `#FFFFFF` | `#12161D` | Text on accent |
| `danger` | `#B91C1C` | `#EF4444` | Error text, destructive intent |
| `env_local` | `#10B981` | `#10B981` | Local environment, connected |
| `env_staging` | `#F59E0B` | `#F59E0B` | Staging environment |
| `env_prod` | `#EF4444` | `#EF4444` | Production environment |
| `cell_dirty_bg` | `#FEF3C7` | `#3A2E14` | Pending edit background |
| `cell_match` | `#EF4444` | `#EF4444` | Search match ring |
| `overlay_scrim` | `#000` @22%† | `#0A0E16` @60% | Behind modals and sheets |

Rules:

- **Contrast:** body and control text ≥ 4.5:1; borders and icons ≥ 3:1. `danger` on
  light is `#B91C1C` for that reason, while destructive *fills* use `env_prod`.
- **Environment pill:** always text + colour — `LOCAL`, `STAGING`, `PROD` — and its
  colour is inherited by the primary CTA when the environment is not local.
- **Selection:** selected row and selected cell share one blue; the active cell adds a
  1px inner ring of `accent`.
- **NULL** is `text_muted`, italic — never an empty-looking cell.
- **Type icons** (table, view, function) may use category hues from the reference:
  table `accent`, view `#8B5CF6`†, function `#F97316`† — decorative only, never status.

### Resolved in `src/theme.rs`

The app previously used the green `#2F6F57` as `accent`. Both product docs reserve blue
for selection/primary and green for local/success, so the tokens now follow that:
`accent` is blue `#2563EB` (5.3:1 on white, so control text passes AA), `selection`
shares it, green lives in `env_local`, and the sidebar is light (`surface_muted`) with
a hairline right border. The `env_*`, `selection`, `surface_muted`, `border_subtle`,
and cell-state tokens are declared and ready for the grid.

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

**Font status:** the product docs specify Space Grotesk (UI) and JetBrains Mono (data).
GPUI only renders fonts it has loaded — this app currently uses the platform default
for both, so *data is not yet monospace*. Either bundle both fonts as assets or accept
the system stack explicitly; decide before the grid is built.

## 6. Space, size, radius

- **Spacing:** 4px base — 4, 8, 12, 16, 24, 32. No other gaps.
- **Control heights:** `sm` 24, `md` 28, `lg` 32.
- **Radius:** 4 (controls, badges, inputs), 6 (rows, buttons at `lg`), 8 (panels,
  modals), 10 (window, sheets, tooltips).
- **Borders:** 1px everywhere; selected cells add a 1px inner ring, not a second border.
- **Elevation:** scrim only. No drop shadows in-app.

## 7. Components

| Component | Anatomy | States | Notes |
|---|---|---|---|
| Toolbar | `[icons] [env pill] [status] [icons]` | default / compact | Never wraps; overflow menu |
| Env pill | dot + `ENV` + `PostgreSQL 18.4 :: host : db` | local / staging / prod | Text always present |
| Nav rail | 56px, icon + optional label | idle / hover / active | Active: left 2px accent bar |
| Sidebar tabs | `Items · Queries · History` | active / inactive | 32px, underline on active |
| Search field | magnifier + input + filter icon | idle / focus / filled | `⌘F` focuses |
| Tree row | chevron + type icon + name | idle / hover / selected / expanded | 28px; indent 16/level |
| Filter row | checkbox + column + operator + value + `Applied` + `−` | enabled / disabled / applied / invalid | Invalid value: `danger` text + message |
| Grid cell | text or NULL | idle / hover / selected / active / dirty / match | See §8 |
| Status bar | actions left, counts and pagination right | idle / filtered / loading | `1 of 1,032 rows selected` |
| Button | label | primary / secondary / ghost / destructive / disabled | 28px `md`, 24px `sm` |
| Text field | label? + input | idle / focus / invalid / disabled | 28px; focus ring 2px `accent` @60% |
| Select | value + chevron | idle / open / disabled | Keyboard: ↑↓ to move, Enter to pick |
| Checkbox | 14px box | unchecked / checked / mixed / disabled | Label is the hit target |
| Segmented tabs | `Data · Structure · Index` | active / inactive | Active: accent text + 2px underline |
| Badge / status dot | dot + label | success / warning / danger / neutral | Never colour alone |
| Modal | header, body, footer | sm / md / lg | Scrim, focus trapped, `Esc` cancels |
| Sheet | two columns, header, footer | md / lg | `Export…`, `Import…` |
| Command palette | query + result rows + footer hint | empty / results / loading | `⌘K`; fuzzy; icon + name + context |

All icon-only controls need an accessible name (`IconButton` label, tooltip for
sighted users). All controls keep a visible focus ring — never `outline: none`.

## 8. Data grid

- **Gutter:** row numbers, 1-based, right-aligned, `metadata` size, `text_subtle`.
- **Header:** type icon (key/type), column name in sentence case, hairline separator;
  sort indicator replaces the left icon, never shifts the label.
- **Rows:** 28px, `border_subtle` divider, no zebra striping (the reference uses none;
  striping plus selection plus dirty cells is three background signals at once).
- **States:**
  - hover: `surface_muted`
  - selected row: `accent` @12% + 2px left accent bar
  - selected cell: solid `accent`, `accent_text`
  - active cell (focused, single): 1px inner `accent` ring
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
- **Editing:** cell enters edit on double-click or Enter; `Esc` reverts, `Enter`/`Tab`
  commits locally; nothing reaches the server until `Commit`.

## 9. Overlays

- **SQL editor:** floating panel over the grid, line numbers, keyword colours by
  safety (read = `env_brand`-tinted, write = `env_staging`, destructive = `env_prod`),
  `Discard` and `Commit` in the footer, `Open in Window` for a long session.
- **Confirmation:** states the exact statements, names the environment, and uses a verb
  on the button (`Send`, `Delete 3 rows`) — never "OK".
- **Export sheet:** item tree with tri-state checkboxes, format tabs (CSV/JSON/SQL/XLSX),
  options, filename, `Export…`.
- **Palette:** fuzzy query, grouped results (tables, queries, actions), each row shows
  icon + name + context; `↑↓` moves, `Enter` opens, `Esc` closes.

## 10. States and feedback

| State | Where | Requirement |
|---|---|---|
| Loading | grid, tree, connect | Preserve layout; label what is loading |
| Empty | grid, tree, sidebar | Title + next action, not just "0 rows" |
| Error | connection, query, tree | Human sentence first, detail second, recovery named |
| Disabled | buttons, inputs | `text_subtle` on `surface_muted`; keep tooltip explaining why |
| Unsaved | tab, cell, row | Dot on the tab, amber cell, count in the status bar |
| Busy | query running | Spinner in the status bar + `Cancel` — the window stays interactive |

## 11. Keyboard

Proposed map; every action below must also exist as a visible control.

| Keys | Action |
|---|---|
| `⌘K` | Command palette |
| `⌘F` | Filter bar focus |
| `⌘↵` | Run / apply |
| `Esc` | Close overlay, cancel edit |
| `↑ ↓ ← →` | Move between cells |
| `Tab` / `⇧Tab` | Next / previous cell |
| `⌘C` | Copy cell, or the selection |
| `Space` | Toggle row selection |
| `⌘⇧C` | Copy selection as CSV |
| `⌘T` / `⌘W` | New / close table tab |

## 12. Accessibility requirements

- Icon-only controls carry a name; the tooltip is not the name.
- Focus is always visible: 2px `accent` ring at 60% with 2px offset.
- Environment, connection, dirty, and error states pair colour with text or icon.
- Text ≥ 4.5:1, UI ≥ 3:1, including muted text on `surface_muted`.
- Every pointer action has a keyboard path; focus order follows the visual order.
- Grid cells are reachable by keyboard and announce column + value.
- Layout survives 200% text scaling: toolbar and status bar may compress, never clip.
- Motion respects the platform reduce-motion setting (§13).

## 13. Motion

- Structural changes are instant: region resizes, tab switches, row selection.
- Overlays: 120ms fade + 4px rise, ease-out; 90ms fade-out.
- Hover: 80ms background change.
- No animation on data updates; no spinner longer than 300ms without text.
- Under reduce-motion: all durations 0, state changes remain identifiable by colour,
  icon, or label.

## 14. Implementation map

**Exists** — `src/theme.rs` (19 colour tokens), `Panel`, `Button`, `EmptyState`,
`ListRow` (canvas + sidebar tones, leading icon), `TextField` (masked, focus), and the
Heroicons asset source in `src/icons.rs`.

**Token gaps** — `surface_muted`, `border_subtle`, `selection`, `selection_text`,
`env_local`, `env_staging`, `env_prod`, `cell_dirty_bg`, `cell_match`,
`overlay_scrim`, plus font roles and the spacing/size/radius scales above.

**Component gaps** — `Toolbar`, `EnvPill`, `NavRail`, `Tabs`, `SidebarTabs`,
`SearchField`, `FilterBar`, `DataGrid`, `StatusBar`, `Select`, `Checkbox`,
`SegmentedControl`, `Badge`, `Modal`, `Sheet`, `CommandPalette`.

**Order of work** — shell (toolbar + env pill + status bar, static) → grid (read-only,
virtualised) → filter bar → tabs → overlays (SQL, confirm, palette, export).

## 15. SQL editor and completion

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

Rules the engine already enforces (`src/sql/completion.rs`): 50-suggestion cap,
case-insensitive prefix ranking, one suggestion per column name when several tables are
in scope, and `*` only for a qualified table.

## 16. Open decisions

1. ~~Chrome tone.~~ **Decided:** light-first; the dark theme will come later from the
   same tokens.
2. ~~Accent.~~ **Decided:** blue `#2563EB` for selection/primary; green is `env_local`.
3. **Fonts.** Bundle Space Grotesk + JetBrains Mono (needed for the monospace data
   rule) or adopt the system stack and drop the product font spec.
4. **Grid density.** 28px rows per the reference, versus the old doc's 32px. The
   recommendation is 28 for the grid and 32 for list rows.
