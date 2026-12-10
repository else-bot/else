// How a line of a rule reads, as GPUI's `rule_line`: a short leading
// `Label:` in bold, then text with `code` spans set on a tint.

/** A run of a rule's line. */
export interface RuleSpan {
  text: string;
  style: "label" | "code" | "plain";
}

/** `line` as runs: a leading label of letters and spaces, 16 characters at
 * most, followed by ": ", then the rest split at backticks. */
export function ruleSpans(line: string): RuleSpan[] {
  const spans: RuleSpan[] = [];
  let rest = line;
  const at = rest.indexOf(": ");
  const label = at > 0 ? rest.slice(0, at) : "";
  if (label.length <= 16 && /^[\p{L} ]+$/u.test(label)) {
    spans.push({ text: `${label}: `, style: "label" });
    rest = rest.slice(at + 2);
  }
  rest.split("`").forEach((text, i) => {
    if (text !== "") spans.push({ text, style: i % 2 === 1 ? "code" : "plain" });
  });
  return spans;
}
