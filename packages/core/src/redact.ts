const RULES: Array<[RegExp, string]> = [
  [/sk-[A-Za-z0-9_-]{12,}/g, "[key]"],
  [/gh[pousr]_[A-Za-z0-9]{20,}/g, "[key]"],
  [/AIza[0-9A-Za-z_-]{20,}/g, "[key]"],
  [/xox[abpr]-[A-Za-z0-9-]{10,}/g, "[key]"],
  [/eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_.-]+/g, "[token]"],
  [/\b(password|passwd|api[_-]?key|token|secret)(\s*[:=]\s*)\S+/gi, "$1$2[hidden]"],
  [/[\w.+-]+@[\w-]+\.[\w.-]+/g, "[email]"],
];

/**
 * Removes things that look like secrets or personal contact details, replaces the
 * home folder with ~, collapses whitespace and shortens the text.
 */
export function redact(text: string, opts: { home?: string; maxLength?: number } = {}): string {
  let t = text;
  if (opts.home) {
    const escaped = opts.home.replace(/[.*+?^${}()|[\]\\]/g, "\\$&").replace(/\\\\/g, "[\\\\/]");
    t = t.replace(new RegExp(escaped, "gi"), "~");
  }
  for (const [re, sub] of RULES) t = t.replace(re, sub);
  t = t.replace(/\s+/g, " ").trim();
  const max = opts.maxLength ?? 300;
  return t.length > max ? `${t.slice(0, max - 1)}…` : t;
}
