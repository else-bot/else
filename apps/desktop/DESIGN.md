# Design

The desktop design is the GPUI app's: a sidebar (240 points), the
conversation at a 760-point reading width, and an optional details panel
(336 points) on the right, separated by resizable dividers; compact
pointer controls; menus and shortcuts for every command.

## Tokens

`theme.json` carries the GPUI palettes' roles (`apps/desktop/src/appearance.rs`,
Quiet Light and Midnight) as NSH tokens: `background` (the conversation),
`sidebar`, `card` (cards, groups), `popover` (dialogs, menus, the mention
list), `primary` and `primary-hover`, `secondary` (quiet buttons), `hover`
and `selected` (rows), `muted-foreground` and `faint-foreground` (meta
text), `destructive`, `warning`, `success`, `bubble-owner`, `star` (the
main bot's badge), `switch-off` and `thumb`. Radii: `--radius` (8) and
`--radius-lg` (12).

## Motion inventory

This slice keeps motion to native state styles; the rest is listed for a
later pass.

- Rows, buttons and menu items: `hover:` and `active:` washes (native).
- Message actions: shown on hover with `group-hover:` (native).
- Switch: the thumb slides and the track recolors (`transition-transform`,
  `transition-colors`).
- Dialogs: fade in and out (`animation="fade"`).
- To do: the typing dots' pulse, the details panel sliding in, the waits
  tray folding, reduced-motion checks.
