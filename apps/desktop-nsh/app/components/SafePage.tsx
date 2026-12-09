// HTML nobody vouches for (an email's, a bot's visual) in a web view, as
// Rust made it (`Pages`): its policy lets no script of its own run and
// nothing load from the network. The one script the web view runs is the
// app's: it hands link presses here, where only web and mail links open,
// outside, and reports the page's height for a page that grows to fit.
//
// Why a web view and not else_visual's offline renderer, as the GPUI app
// uses: the page lays out natively at any width, its text selects and
// copies, its links are real, and nothing needs a worker process; the
// policy keeps it as offline as the renderer was.
import { colorScheme, signal, token, View, WebView } from "nsh";
import { type Page, type PageTheme, Pages } from "else-native";

/** The script the web view runs in every page (the app's, not the page's,
 * so the page's policy does not stop it): a press on a link posts
 * `{"link": url}` instead of following it, and the page posts
 * `{"height": px}` whenever its content's height changes. */
const SCRIPT = `(function () {
  var post = function (message) { window.nsh.postMessage(JSON.stringify(message)); };
  document.addEventListener("click", function (event) {
    var link = event.target && event.target.closest ? event.target.closest("a[href]") : null;
    if (!link) return;
    event.preventDefault();
    post({ link: link.href });
  }, true);
  var last = 0;
  var size = function () {
    var height = Math.ceil(document.body ? document.body.getBoundingClientRect().height : 0);
    if (height !== last) { last = height; post({ height: height }); }
  };
  size();
  if (window.ResizeObserver && document.body) new ResizeObserver(size).observe(document.body);
})();`;

/** The app's theme as a visual reads it. */
export function pageTheme(): PageTheme {
  return {
    dark: colorScheme() === "dark",
    background: token("background"),
    foreground: token("foreground"),
    muted: token("muted"),
    mutedForeground: token("muted-foreground"),
    card: token("card"),
    border: token("border"),
    primary: token("primary"),
    primaryForeground: token("primary-foreground"),
    accent: token("accent"),
    success: token("success"),
    warning: token("warning"),
    danger: token("destructive"),
    radius: Number(token("radius")) || 8,
  };
}

/** `page` in a web view; with `fit`, as tall as its content (to `max`). */
export function SafePage(props: { page: Page; label: string; fit?: boolean; max?: number; class?: string }) {
  const height = signal(props.fit ? 40 : 0);
  return (
    <View class={props.class ?? ""} style={props.fit ? { height: height() } : undefined}>
      <WebView
        html={props.page.html}
        javaScriptEnabled
        injectedJavaScript={SCRIPT}
        allowNavigation={[]}
        incognito
        scrollable={!props.fit}
        accessibilityLabel={props.label}
        class="flex-1"
        onMessage={({ data }) => {
          let message: { link?: string; height?: number };
          try {
            message = JSON.parse(data);
          } catch {
            return;
          }
          if (typeof message.link === "string") Pages.openLink(message.link).catch(() => {});
          if (props.fit && typeof message.height === "number" && message.height > 0) {
            height.set(Math.min(message.height, props.max ?? 4000));
          }
        }}
      />
    </View>
  );
}
