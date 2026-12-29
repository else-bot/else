// Alerts more than one screen shows.
import { AlertDialog } from "nsh/base";

/** Shows what went wrong in an alert titled `title`. */
export function showError(title: string) {
  return (error: unknown) => {
    const description = error instanceof Error ? error.message : String(error);
    AlertDialog.show({ title, description, actions: [{ id: "ok", label: "OK", role: "cancel" }] });
  };
}
