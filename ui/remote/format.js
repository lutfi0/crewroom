// Draws what an AI wrote (Markdown) for a narrow screen. Everything is built as elements and text,
// never from an HTML string, so nothing in a conversation can turn into markup.
"use strict";
(() => {
  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined) e.textContent = text;
    return e;
  };

  // `code`, **bold**, [label](address), and a bare web address.
  const MARK = /`([^`\n]+)`|\*\*([^\n]+?)\*\*|\[([^\]\n]+)\]\(([^)\n]+)\)|(https?:\/\/[^\s<>"'`]+)/g;

  const link = (address, label) => {
    const a = el("a", "", label);
    a.href = address;
    a.target = "_blank";
    a.rel = "noopener noreferrer";
    return a;
  };

  function inline(into, text) {
    let at = 0;
    for (const m of text.matchAll(MARK)) {
      into.append(text.slice(at, m.index));
      at = m.index + m[0].length;
      if (m[1] !== undefined) into.append(el("code", "", m[1]));
      else if (m[2] !== undefined) {
        const b = el("b");
        inline(b, m[2]);
        into.append(b);
      } else if (m[3] !== undefined) {
        // Only web addresses are opened; a file on the computer is just its name here.
        into.append(/^https?:\/\//.test(m[4]) ? link(m[4], m[3]) : m[3]);
      } else {
        // The punctuation that ends the sentence is not part of the address.
        const address = m[5].replace(/[.,;:!?)\]}]+$/, "");
        into.append(link(address, address), m[5].slice(address.length));
      }
    }
    into.append(text.slice(at));
    return into;
  }

  const FENCE = /^\s*```\s*([\w+#.-]*)\s*$/;
  const ITEM = /^(\s*)([-*•]|\d{1,3}[.)])\s+(.*)$/;
  const HEADING = /^\s*#{1,6}\s+(.*)$/;
  const QUOTE = /^\s*>\s?(.*)$/;
  const RULE = /^\s*([-*_])(\s*\1){2,}\s*$/;
  const DIVIDER = /^\s*\|?\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)*\|?\s*$/;
  const cells = (line) => line.trim().replace(/^\|/, "").replace(/\|$/, "").split(/(?<!\\)\|/).map((c) => c.trim().replace(/\\\|/g, "|"));
  const isTable = (lines, i) => lines[i].includes("|") && i + 1 < lines.length && lines[i + 1].includes("|") && DIVIDER.test(lines[i + 1]);
  const starts = (lines, i) => FENCE.test(lines[i]) || ITEM.test(lines[i]) || HEADING.test(lines[i]) || QUOTE.test(lines[i]) || RULE.test(lines[i]) || isTable(lines, i);

  window.formatAnswer = (source) => {
    const out = document.createDocumentFragment();
    const lines = String(source).replace(/\r\n?/g, "\n").split("\n");
    let i = 0;
    while (i < lines.length) {
      const line = lines[i];
      if (!line.trim()) {
        i++;
      } else if (FENCE.test(line)) {
        const code = [];
        // A block that was cut off before its end is still code.
        for (i++; i < lines.length && !/^\s*```\s*$/.test(lines[i]); i++) code.push(lines[i]);
        i++;
        const pre = el("pre");
        pre.append(el("code", "", code.join("\n")));
        out.append(pre);
      } else if (isTable(lines, i)) {
        const table = el("table");
        const row = (values, tag) => {
          const tr = el("tr");
          for (const v of values) tr.append(inline(el(tag), v));
          table.append(tr);
        };
        row(cells(line), "th");
        for (i += 2; i < lines.length && lines[i].includes("|") && lines[i].trim(); i++) row(cells(lines[i]), "td");
        // A wide table slides sideways on its own; the page does not.
        const wrap = el("div", "wide");
        wrap.append(table);
        out.append(wrap);
      } else if (HEADING.test(line)) {
        out.append(inline(el("div", "h"), HEADING.exec(line)[1]));
        i++;
      } else if (RULE.test(line)) {
        out.append(el("hr"));
        i++;
      } else if (ITEM.test(line)) {
        const list = el("div", "list");
        while (i < lines.length && ITEM.test(lines[i])) {
          const [, indent, mark, text] = ITEM.exec(lines[i]);
          let rest = text;
          // An item too long for one line goes on, indented, below it.
          for (i++; i < lines.length && /^\s+\S/.test(lines[i]) && !starts(lines, i); i++) rest += ` ${lines[i].trim()}`;
          const item = el("div", `item d${Math.min(3, Math.floor(indent.length / 2))}`);
          item.append(el("span", "mark", /\d/.test(mark) ? mark : "•"), inline(el("span"), rest));
          list.append(item);
        }
        out.append(list);
      } else if (QUOTE.test(line)) {
        const said = [];
        for (; i < lines.length && QUOTE.test(lines[i]); i++) said.push(QUOTE.exec(lines[i])[1]);
        out.append(inline(el("blockquote"), said.join("\n")));
      } else {
        const said = [line];
        for (i++; i < lines.length && lines[i].trim() && !starts(lines, i); i++) said.push(lines[i]);
        out.append(inline(el("p"), said.join("\n")));
      }
    }
    return out;
  };
})();
