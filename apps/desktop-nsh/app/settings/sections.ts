// The Settings sheet's sections, in the GPUI app's order: what each is
// called, its icon, the group its row sits under, and the pane it shows.
import type { JSX } from "nsh";
import type { IconName } from "../ui/Icon";
import { BackupsPane } from "./BackupsPane";
import { ComputersPane } from "./ComputersPane";
import { EmailPane } from "./EmailPane";
import { McpPane } from "./McpPane";
import { ProvidersPane } from "./ProvidersPane";
import { ServerPane } from "./ServerPane";
import { SkillsPane } from "./SkillsPane";
import { SocialsPane } from "./SocialsPane";
import { UpdatesPane } from "./UpdatesPane";
import { UsagePane } from "./UsagePane";
import { VaultPane } from "./VaultPane";

/** What the sheet hands each pane. */
export interface PaneProps {
  /** Closes the sheet, as opening a server or a bot does. */
  onClose: () => void;
  /** Says whether the pane holds edits that leaving would discard. */
  onDirty: (dirty: boolean) => void;
}

export type SectionId =
  | "server"
  | "updates"
  | "providers"
  | "email"
  | "socials"
  | "mcp"
  | "skills"
  | "vault"
  | "usage"
  | "computers"
  | "backups";

export interface Section {
  id: SectionId;
  title: string;
  icon: IconName;
  /** "This app" or "This server". */
  group: "app" | "server";
  pane: (props: PaneProps) => JSX.Element;
}

export const SECTIONS: Section[] = [
  { id: "server", title: "Servers", icon: "server", group: "app", pane: ServerPane },
  { id: "updates", title: "App updates", icon: "download", group: "app", pane: () => UpdatesPane({ target: "app" }) },
  { id: "providers", title: "Providers", icon: "cpu", group: "server", pane: ProvidersPane },
  { id: "email", title: "Email", icon: "mail", group: "server", pane: EmailPane },
  { id: "socials", title: "Socials", icon: "message-square", group: "server", pane: SocialsPane },
  { id: "mcp", title: "MCP", icon: "plug", group: "server", pane: McpPane },
  { id: "skills", title: "Skills", icon: "file-text", group: "server", pane: SkillsPane },
  { id: "vault", title: "Vault", icon: "lock", group: "server", pane: VaultPane },
  { id: "usage", title: "Usage", icon: "gauge", group: "server", pane: UsagePane },
  { id: "computers", title: "Computers", icon: "monitor", group: "server", pane: ComputersPane },
  { id: "backups", title: "Backups", icon: "cloud-upload", group: "server", pane: BackupsPane },
];
