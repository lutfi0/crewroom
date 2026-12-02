// Links in a terminal: the ones a tool marks as links (OSC 8) and plain web addresses in its text. A
// click opens them in the person's own browser through Crewroom, instead of xterm's default, which
// asks with a browser dialog and then tries to open a window the app does not allow.
import type { Terminal } from "@xterm/xterm";

/** Web addresses in plain text. The end is trimmed of punctuation that closes the sentence around it. */
const URL_RE = /https?:\/\/[^\s"'<>`]+/g;

export function trimUrl(url: string): string {
  let u = url;
  for (;;) {
    let next = u.replace(/[.,;:!?\]}>]+$/, "");
    // A closing bracket belongs to the address only when the address opened one (Wikipedia-style).
    if (next === u && u.endsWith(")") && (u.match(/\)/g) ?? []).length > (u.match(/\(/g) ?? []).length) next = u.slice(0, -1);
    if (next === u) return u;
    u = next;
  }
}

export function wireLinks(x: Terminal, open: (url: string) => void): void {
  x.options.linkHandler = {
    allowNonHttpProtocols: false,
    activate: (_e, uri) => open(uri),
  };
  x.registerLinkProvider({
    provideLinks(y, done) {
      const line = x.buffer.active.getLine(y - 1)?.translateToString(true) ?? "";
      const links = [];
      for (const m of line.matchAll(URL_RE)) {
        const text = trimUrl(m[0]);
        if (text.length < 10) continue;
        const at = m.index ?? 0;
        links.push({
          text,
          range: { start: { x: at + 1, y }, end: { x: at + text.length, y } },
          decorations: { underline: true, pointerCursor: true },
          activate: () => open(text),
        });
      }
      done(links.length ? links : undefined);
    },
  });
}
