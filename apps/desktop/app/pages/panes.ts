// How the shell's panes fit a narrow window, as the GPUI app fitted them:
// the conversation keeps 360 points, so while the details panel shows and
// the saved widths do not fit, the sidebar hides, and the details panel
// takes no more than the conversation leaves (at least its 280 minimum).

/** The conversation's least width. */
export const CONVERSATION_MIN = 360;
/** The details panel's least width. */
export const DETAILS_MIN = 280;

/** The panes for a shell `width` points wide (null before its first
 * layout) with the saved `sidebar` and `details` widths. */
export function fitPanes(
  width: number | null,
  sidebar: number,
  details: number,
  detailsShown: boolean,
): { sidebarShown: boolean; details: number } {
  if (width === null) return { sidebarShown: true, details };
  const crowded = detailsShown && width < sidebar + details + CONVERSATION_MIN;
  return {
    sidebarShown: !crowded,
    details: Math.min(details, Math.max(width - CONVERSATION_MIN, DETAILS_MIN)),
  };
}
