# ratatui (Cascade's own)

A drop-in for the part of `ratatui` 0.30 the workspace uses, with no outside crates; it draws through
`own/crossterm`.

## Mirrored API

- `Terminal` (`new`, `draw`, `clear`, `flush`, `autoresize`, `resize`, `show_cursor`, `hide_cursor`, `backend`,
  `backend_mut`, `size`), `Frame` (`area`, `render_widget`, `render_stateful_widget`, `set_cursor_position`),
  `CompletedFrame`.
- `backend`: `Backend`, `CrosstermBackend`, `WindowSize`.
- `layout`: `Rect`, `Position`, `Size`, `Margin`, `Direction`, `Alignment`, `Constraint` (`Length`, `Min`, `Max`,
  `Percentage`, `Ratio`, `Fill`), `Layout` (`default`, `new`, `vertical`, `horizontal`, `direction`, `constraints`,
  `margin`, `spacing`, `flex`, `split`, `areas`), `Flex`.
- `style`: `Color`, `Modifier`, `Style` (`fg`, `bg`, `add_modifier`, `remove_modifier`, `patch`), `Stylize`.
- `text`: `Span`, `Line`, `Text` with their `From` conversions.
- `widgets`: `Widget`, `StatefulWidget`, `WidgetRef`, `Block` (titles, borders, border types, padding),
  `Borders`, `Paragraph` (`wrap`, `scroll`, `alignment`), `Wrap`, `List`, `ListItem`, `ListState`, `Clear`.
- `buffer`: `Buffer`, `Cell`. `prelude`. `ratatui::crossterm` re-export.

## Known gaps

- The layout solver is a priority pass, not cassowary: Length/Percentage/Ratio/Max first, Min grows, Fill shares
  the rest, overflow shrinks from the end (`src/layout.rs`).
- Character widths come from a compact table, not full UAX #11 data (`src/width.rs`).
- Not mirrored: `Table`, `Tabs`, `Gauge`, `Chart`, `Canvas`, `Scrollbar`, `Sparkline`, `BarChart`, `TestBackend`,
  `Viewport::Inline`, the layout cache.
