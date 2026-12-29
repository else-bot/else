// The app's icons: Lucide's, the set the GPUI desktop draws, tinted with a
// theme token so they follow the appearance.
import { Image, token } from "nsh";
import arrowUp from "../../assets/icons/arrow-up.svg";
import badgeCheck from "../../assets/icons/badge-check.svg";
import circleQuestionMark from "../../assets/icons/circle-question-mark.svg";
import lockKeyhole from "../../assets/icons/lock-keyhole.svg";
import settings from "../../assets/icons/settings.svg";
import bellOff from "../../assets/icons/bell-off.svg";
import check from "../../assets/icons/check.svg";
import circleOff from "../../assets/icons/circle-off.svg";
import chevronDown from "../../assets/icons/chevron-down.svg";
import chevronUp from "../../assets/icons/chevron-up.svg";
import ellipsis from "../../assets/icons/ellipsis.svg";
import externalLink from "../../assets/icons/external-link.svg";
import chevronLeft from "../../assets/icons/chevron-left.svg";
import chevronRight from "../../assets/icons/chevron-right.svg";
import clock from "../../assets/icons/clock.svg";
import copy from "../../assets/icons/copy.svg";
import download from "../../assets/icons/download.svg";
import fileText from "../../assets/icons/file-text.svg";
import hand from "../../assets/icons/hand.svg";
import folderPlus from "../../assets/icons/folder-plus.svg";
import hourglass from "../../assets/icons/hourglass.svg";
import laptop from "../../assets/icons/laptop.svg";
import loaderCircle from "../../assets/icons/loader-circle.svg";
import mail from "../../assets/icons/mail.svg";
import panelRight from "../../assets/icons/panel-right.svg";
import paperclip from "../../assets/icons/paperclip.svg";
import pencil from "../../assets/icons/pencil.svg";
import plus from "../../assets/icons/plus.svg";
import refreshCw from "../../assets/icons/refresh-cw.svg";
import reply from "../../assets/icons/reply.svg";
import rotateCw from "../../assets/icons/rotate-cw.svg";
import search from "../../assets/icons/search.svg";
import server from "../../assets/icons/server.svg";
import shieldCheck from "../../assets/icons/shield-check.svg";
import squarePen from "../../assets/icons/square-pen.svg";
import square from "../../assets/icons/square.svg";
import star from "../../assets/icons/star.svg";
import terminal from "../../assets/icons/terminal.svg";
import thumbsDown from "../../assets/icons/thumbs-down.svg";
import thumbsUp from "../../assets/icons/thumbs-up.svg";
import triangleAlert from "../../assets/icons/triangle-alert.svg";
import eye from "../../assets/icons/eye.svg";
import gauge from "../../assets/icons/gauge.svg";
import maximize2 from "../../assets/icons/maximize-2.svg";
import minimize2 from "../../assets/icons/minimize-2.svg";
import cloud from "../../assets/icons/cloud.svg";
import x from "../../assets/icons/x.svg";
import undo2 from "../../assets/icons/undo-2.svg";
import folder from "../../assets/icons/folder.svg";
import users from "../../assets/icons/users.svg";
import arrowRight from "../../assets/icons/arrow-right.svg";
// The Settings sheet's.
import cloudUpload from "../../assets/icons/cloud-upload.svg";
import cpu from "../../assets/icons/cpu.svg";
import eyeOff from "../../assets/icons/eye-off.svg";
import lock from "../../assets/icons/lock.svg";
import messageSquare from "../../assets/icons/message-square.svg";
import monitor from "../../assets/icons/monitor.svg";
import plug from "../../assets/icons/plug.svg";
import send from "../../assets/icons/send.svg";
import trash from "../../assets/icons/trash.svg";
import zap from "../../assets/icons/zap.svg";
// The sidebar's stopped and failed bots.
import pause from "../../assets/icons/pause.svg";
import circleX from "../../assets/icons/circle-x.svg";

const ICONS = {
  "arrow-up": arrowUp,
  "bell-off": bellOff,
  check,
  // A settled card that granted nothing.
  "circle-off": circleOff,
  "chevron-down": chevronDown,
  "chevron-up": chevronUp,
  // A row's actions menu (Details: a routine's).
  ellipsis,
  // A waiting job's link, such as its PR.
  "external-link": externalLink,
  "chevron-left": chevronLeft,
  "chevron-right": chevronRight,
  clock,
  copy,
  download,
  "file-text": fileText,
  "folder-plus": folderPlus,
  hand,
  hourglass,
  laptop,
  "loader-circle": loaderCircle,
  mail,
  "panel-right": panelRight,
  paperclip,
  pencil,
  plus,
  "refresh-cw": refreshCw,
  reply,
  "rotate-cw": rotateCw,
  search,
  server,
  "shield-check": shieldCheck,
  square,
  "square-pen": squarePen,
  star,
  terminal,
  "thumbs-down": thumbsDown,
  "thumbs-up": thumbsUp,
  "triangle-alert": triangleAlert,
  eye,
  gauge,
  "maximize-2": maximize2,
  "minimize-2": minimize2,
  cloud,
  x,
  undo: undo2,
  folder,
  users,
  "arrow-right": arrowRight,
  // What a waiting bot needs, in the sidebar.
  "badge-check": badgeCheck,
  "circle-question-mark": circleQuestionMark,
  "lock-keyhole": lockKeyhole,
  // The sidebar's Settings button.
  settings,
  // The Settings sheet's.
  "cloud-upload": cloudUpload,
  cpu,
  "eye-off": eyeOff,
  lock,
  "message-square": messageSquare,
  monitor,
  plug,
  send,
  trash,
  // Create bot's Fast speed.
  zap,
  // A stopped bot and a failed one, in the sidebar.
  pause,
  "circle-x": circleX,
} as const;

export type IconName = keyof typeof ICONS;

/** What color an icon takes: a role of the theme. */
export type IconTone =
  | "foreground"
  | "muted"
  | "faint"
  | "primary"
  | "success"
  | "on-primary"
  | "warning"
  | "destructive"
  | "star"
  | "background";

const TONES: Record<IconTone, () => string> = {
  foreground: () => token("foreground"),
  muted: () => token("muted-foreground"),
  faint: () => token("faint-foreground"),
  primary: () => token("primary"),
  success: () => token("success"),
  "on-primary": () => token("primary-foreground"),
  warning: () => token("warning"),
  destructive: () => token("destructive"),
  star: () => token("star"),
  background: () => token("background"),
};

/** Icon sizes in points: 10 (2xs, inside badges), 12 (xs), 14 (sm, the default), 16 (md), 20 (lg). */
export type IconSize = "2xs" | "xs" | "sm" | "md" | "lg";

const SIZES: Record<IconSize, string> = { "2xs": "size-2.5", xs: "size-3", sm: "size-3.5", md: "size-4", lg: "size-5" };

export function Icon(props: { name: IconName; tone?: IconTone; size?: IconSize; label?: string }) {
  return (
    <Image
      src={ICONS[props.name]}
      accessibilityLabel={props.label}
      accessibilityElementsHidden={!props.label}
      class={SIZES[props.size ?? "sm"]}
      style={{ tintColor: TONES[props.tone ?? "foreground"]() }}
    />
  );
}
