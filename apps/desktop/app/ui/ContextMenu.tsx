// Context menus. macOS and Windows show the platform's own (`Menu.popup`).
// On Linux the menu is drawn inside the window, as the GPUI app drew its
// menus (`deferred(anchored(…))`): NSH shows a Linux menu in a popup
// surface of its own, and a compositor that blurs behind popups
// (Hyprland's `blur:popups`, on by default in Omarchy) darkens only the
// part of the menu's soft shadow above its alpha cutoff, which leaves a
// hard dark band around the menu. Drawn in the window, the shadow blends
// with the window as the rest of the app's shadows do; like GPUI's, the
// menu stays inside the window.
import type { JSX } from "nsh";
import { cleanup, effect, keymap, Overlay, platform, signal, Text, untracked, View, type ViewRef, windowSize } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { Menu, type MenuItem } from "nsh/desktop";
import { label as keyLabel } from "./Button";
import { Icon } from "./Icon";

type Point = { x: number; y: number };
type Entry = MenuItem | null | undefined | false;
type Action = Exclude<MenuItem, { type: "separator" }>;
type Row = { kind: "separator" } | { kind: "item"; item: Action; submenu: Row[] | null };

/** Menus are drawn in the window rather than by the platform. */
const inWindow = platform.os === "linux";

/** The menu's distance from the window's edges. */
const MARGIN = 4;
/** The panel's border and padding: a submenu's first row lines up with the
 * row that opened it. */
const INSET = 5;

/** Where the last press went down in the window: a menu opened without a
 * point (a button's) opens there, as the platform's opens at the pointer. */
let lastPress: Point | null = null;

type Shown = { rows: Row[]; at: Point; closed: () => void };
const shown = signal<Shown | null>(null);

/** Shows `items` as a context menu with its top left corner at `at` (the
 * window's coordinates, as `Menu.popup` takes them), below `at` when it is
 * a view (the button that opened it, by the keyboard too), else at the
 * pointer. Resolves once the menu closes, after a chosen item's `onSelect`
 * ran. Menus show in the main window's root view, not over a dialog. */
export async function showMenu(items: readonly Entry[], at?: Point | ViewRef | null): Promise<void> {
  const point = at && "measure" in at ? await below(at) : (at ?? undefined);
  if (!inWindow) return Menu.popup(items, point);
  dismiss();
  const rows = toRows(items);
  return new Promise((closed) => shown.set({ rows, at: point ?? lastPress ?? { x: 0, y: 0 }, closed }));
}

/** The bottom left corner of `view`, where a menu it opens goes. */
async function below(view: ViewRef): Promise<Point | undefined> {
  const m = await view.measure();
  return m ? { x: m.pagePosition.x, y: m.pagePosition.y + m.bounds.size.height } : undefined;
}

/** The items as rows: no empty entries, inline sections between
 * separators, and no separator first, last or next to another. */
function toRows(items: readonly Entry[]): Row[] {
  const out: Row[] = [];
  const push = (row: Row) => {
    if (row.kind === "separator" && (out.length === 0 || out[out.length - 1].kind === "separator")) return;
    out.push(row);
  };
  for (const item of items) {
    if (!item) continue;
    if ("type" in item && item.type === "separator") {
      push({ kind: "separator" });
    } else if (!("type" in item)) {
      if (item.submenu && item.inline) {
        push({ kind: "separator" });
        for (const row of toRows(item.submenu)) push(row);
        push({ kind: "separator" });
      } else {
        push({ kind: "item", item, submenu: item.submenu ? toRows(item.submenu) : null });
      }
    }
  }
  while (out.length > 0 && out[out.length - 1].kind === "separator") out.pop();
  return out;
}

/** Closes the menu shown, if any, after running `then`. */
function dismiss(then?: () => void) {
  const now = untracked(shown);
  if (!now) return;
  shown.set(null);
  try {
    then?.();
  } finally {
    now.closed();
  }
}

/** Where the window's menus are drawn: once, around the window's content.
 * It notes where presses go down, for menus opened without a point. */
export function MenuHost(props: { children: JSX.Element }) {
  if (!inWindow) return props.children;
  return (
    <View
      class="flex-1"
      onTouchStartCapture={(e) => {
        lastPress = { x: e.pageX, y: e.pageY };
      }}
    >
      {props.children}
      {() => {
        const now = shown();
        return now ? untracked(() => <Menus shown={now} />) : null;
      }}
    </View>
  );
}

/** A menu's open panel: its rows, where its parent's row opened it, the
 * row the pointer or the keyboard is on, and where the panel went. */
type Level = {
  /** Tells a panel from the one it replaced at its depth. */
  id: number;
  depth: number;
  /** The parent's row that opened it. */
  opener: number;
  rows: Row[];
  /** The parent panel's frame and the opening row's top in it; none for the menu itself. */
  from: { frame: Frame; rowTop: number } | null;
  active: number;
};
type Frame = { x: number; y: number; width: number; height: number };

function Menus(props: { shown: Shown }) {
  let ids = 0;
  const levels = signal<Level[]>([{ id: ids++, depth: 0, opener: -1, rows: props.shown.rows, from: null, active: -1 }]);
  const frames = signal<(Frame | null)[]>([]);
  const rowTops: number[][] = [];

  const setActive = (depth: number, index: number) => {
    const now = levels();
    if (now.length === depth + 1 && now[depth].active === index) return;
    levels.set(now.slice(0, depth + 1).map((l, d) => (d === depth ? { ...l, active: index } : l)));
  };

  const enabled = (row: Row | undefined) => row?.kind === "item" && !row.item.disabled;

  /** Opens the submenu of `depth`'s row `index`, its first row active when
   * the keyboard opened it. */
  const openSubmenu = (depth: number, index: number, keyboard: boolean) => {
    const row = levels()[depth]?.rows[index];
    const frame = frames()[depth];
    if (!row || row.kind !== "item" || !row.submenu || row.item.disabled || !frame) return;
    const open = levels()[depth + 1];
    if (open?.opener === index) {
      if (keyboard) setActive(depth + 1, open.rows.findIndex(enabled));
      return;
    }
    const sub = row.submenu;
    const now = levels().slice(0, depth + 1);
    now[depth] = { ...now[depth], active: index };
    now.push({
      id: ids++,
      depth: depth + 1,
      opener: index,
      rows: sub,
      from: { frame, rowTop: rowTops[depth]?.[index] ?? 0 },
      active: keyboard ? sub.findIndex(enabled) : -1,
    });
    frames.set(frames().slice(0, depth + 1));
    levels.set(now);
  };

  const choose = (depth: number, index: number, keyboard: boolean) => {
    const row = levels()[depth]?.rows[index];
    if (!row || row.kind !== "item" || row.item.disabled) return;
    if (row.submenu) return openSubmenu(depth, index, keyboard);
    dismiss(row.item.onSelect);
  };

  // The keyboard moves through the deepest panel, as the platform's menus.
  const step = (by: 1 | -1) => {
    const all = levels();
    const depth = all.length - 1;
    const { rows, active } = all[depth];
    // With no row active, Down starts at the first row and Up at the last.
    const start = active >= 0 ? active : by > 0 ? -1 : rows.length;
    for (let n = 1; n <= rows.length; n++) {
      const at = (((start + by * n) % rows.length) + rows.length) % rows.length;
      if (enabled(rows[at])) return setActive(depth, at);
    }
  };
  const chooseActive = () => {
    const depth = levels().length - 1;
    choose(depth, levels()[depth].active, true);
  };
  // The arrows come before a focused view's own bindings (a field's caret).
  const unbindArrows = keymap.bind(
    {
      up: () => step(-1),
      down: () => step(1),
      right: () => {
        const depth = levels().length - 1;
        openSubmenu(depth, levels()[depth].active, true);
      },
      left: () => {
        if (levels().length > 1) levels.set(levels().slice(0, -1));
      },
    },
    { when: "always", overFocused: true },
  );
  // Return and Space choose in the menu rather than press the focused
  // control (the button that opened it): only the focus' own bindings
  // take those keys from a control.
  const unbindChoose = keymap.bind(
    { enter: chooseActive, space: chooseActive },
    { when: "always", forFocus: true, overFocused: true },
  );
  cleanup(() => {
    unbindArrows();
    unbindChoose();
  });

  // A resized window closes the menu, which no longer points where it was opened.
  let first = true;
  effect(() => {
    windowSize();
    if (!first) untracked(() => dismiss());
    first = false;
  });

  return (
    <Overlay
      class="inset-0"
      onCancel={() => (levels().length > 1 ? levels.set(levels().slice(0, -1)) : dismiss())}
    >
      {/* A press outside the menu closes it and goes no further, as the
          platform's menus take it. */}
      <BaseButton
        testID="context-menu-backdrop"
        accessible={false}
        focusable={false}
        class="absolute inset-0"
        onPressDown={() => dismiss()}
        onContextMenu={() => dismiss()}
      />
      <Each of={levels()} key={(level) => String(level.id)}>
        {(level) => (
          <Panel
            level={level()}
            opened={levels()[level().depth + 1]?.opener ?? -1}
            at={props.shown.at}
            onFrame={(frame) => {
              const depth = level().depth;
              const now = frames().slice(0, depth);
              now[depth] = frame;
              frames.set(now);
            }}
            onRowTop={(index, top) => {
              const depth = level().depth;
              rowTops[depth] ??= [];
              rowTops[depth][index] = top;
            }}
            onHover={(index) => {
              const { depth, rows } = level();
              const row = rows[index];
              if (row.kind === "item" && row.submenu && !row.item.disabled) openSubmenu(depth, index, false);
              else setActive(depth, index);
            }}
            onPress={(index) => choose(level().depth, index, false)}
          />
        )}
      </Each>
    </Overlay>
  );
}

function Panel(props: {
  level: Level;
  /** The row whose submenu is open, or -1. */
  opened: number;
  at: Point;
  onFrame: (frame: Frame) => void;
  onRowTop: (index: number, top: number) => void;
  onHover: (index: number) => void;
  onPress: (index: number) => void;
}) {
  const size = signal<{ width: number; height: number } | null>(null);
  const refs: ViewRef[] = [];
  // A column for check marks when any row of this panel has one.
  // The rows stay as they are while the panel is open; only the active one changes.
  const rows = untracked(() => props.level.rows);
  const checks = rows.some((row) => row.kind === "item" && row.item.checked !== undefined);
  const place = (): Point | null => {
    const s = size();
    if (!s) return null;
    const win = windowSize();
    const from = props.level.from;
    let x: number;
    let y: number;
    if (from) {
      // Beside the row that opened it, on the left when the right has no room.
      x = from.frame.x + from.frame.width - 2;
      if (x + s.width > win.width - MARGIN) x = from.frame.x - s.width + 2;
      y = from.frame.y + from.rowTop - INSET;
    } else {
      // At the point, above it when there is no room below.
      x = props.at.x;
      if (x + s.width > win.width - MARGIN) x = win.width - MARGIN - s.width;
      y = props.at.y;
      if (y + s.height > win.height - MARGIN) y = Math.max(MARGIN, props.at.y - s.height);
    }
    x = Math.max(MARGIN, x);
    y = Math.max(MARGIN, Math.min(y, win.height - MARGIN - s.height));
    return { x, y };
  };
  effect(() => {
    const p = place();
    const s = size();
    if (p && s) untracked(() => props.onFrame({ ...p, ...s }));
  });
  return (
    <View
      role="menu"
      testID={`context-menu-${props.level.depth}`}
      accessibilityActiveDescendant={refs[props.level.active] ?? null}
      class="absolute min-w-[180px] max-w-[320px] rounded-(--radius) border border-border bg-popover p-1 shadow-lg"
      style={{ left: place()?.x ?? 0, top: place()?.y ?? 0, opacity: place() ? 1 : 0 }}
      onLayout={(e) => {
        const now = size();
        const { width, height } = e.bounds.size;
        if (!now || now.width !== width || now.height !== height) size.set({ width, height });
      }}
    >
      {rows.map((row, index) =>
        row.kind === "separator" ? (
          <View class="-mx-1 my-1 h-px bg-border" />
        ) : (
          <BaseButton
            ref={(node: ViewRef) => {
              refs[index] = node;
            }}
            role={row.item.checked !== undefined ? "menuitemcheckbox" : "menuitem"}
            accessibilityLabel={row.item.label}
            accessibilityState={{
              disabled: !!row.item.disabled,
              checked: row.item.checked,
              expanded: row.submenu ? props.opened === index : undefined,
            }}
            disabled={row.item.disabled}
            onPress={() => props.onPress(index)}
            onMouseEnter={() => props.onHover(index)}
            onLayout={(e) => props.onRowTop(index, e.bounds.origin.y)}
            class={`h-7 flex-row items-center gap-2 rounded-[6px] px-2 ${
              row.item.disabled ? "opacity-45" : "cursor-pointer"
            } ${props.level.active === index && !row.item.disabled ? "bg-hover" : ""}`}
          >
            <If when={checks}>
              <View class="w-4 items-center">
                <If when={row.item.checked}>
                  <Icon name="check" size="xs" />
                </If>
              </View>
            </If>
            <Text class="line-clamp-1 flex-1 text-[13px] text-popover-foreground">{row.item.label ?? ""}</Text>
            <If when={row.item.shortcut}>
              {(keys) => <Text class="text-[11px] text-muted-foreground">{keyLabel(keys())}</Text>}
            </If>
            <If when={row.submenu}>
              <Icon name="chevron-right" tone="muted" size="xs" />
            </If>
          </BaseButton>
        ),
      )}
    </View>
  );
}
