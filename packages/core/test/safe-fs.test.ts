import path from "node:path";
import { describe, expect, it } from "vitest";
import { AccessDenied, SafeFs } from "../src/safe-fs.js";
import { redact } from "../src/redact.js";

const root = path.resolve("/data/history");
const fs = new SafeFs([root]);

describe("SafeFs", () => {
  it.each([
    "/data/history/a/session.jsonl",
    "/data/history/2026/10/rollout-1.jsonl",
    "/data/history/token-usage-project/s.jsonl",
  ])("allows %s", (p) => {
    expect(fs.isAllowed(p)).toBe(true);
  });

  it.each([
    ["/data/other/file.jsonl", "outside the root"],
    ["/data/history/../other/file.jsonl", "escape with .."],
    ["/data/history-evil/file.jsonl", "a sibling with the same prefix"],
    ["/data/history/.credentials.json", "credentials file"],
    ["/data/history/auth.json", "auth file"],
    ["/data/history/1234.abcdef.key", "key file"],
    ["/data/history/.env.local", "env file"],
    ["/data/history/.sandbox-secrets/x.jsonl", "secret folder"],
    ["/data/history/Cookies", "cookie store"],
  ])("denies %s (%s)", (p) => {
    expect(() => fs.check(p)).toThrow(AccessDenied);
  });
});

describe("redact", () => {
  it("hides common secret shapes", () => {
    const out = redact("token: abc123 ghp_abcdefghijklmnopqrstuvwxyz AIzaSyA1234567890abcdefghij password=hunter2");
    expect(out).toBe("token: [hidden] [key] [key] password=[hidden]");
  });

  it("replaces the home folder with either slash style", () => {
    expect(redact("C:\\Users\\ana\\proj and C:/Users/ana/x", { home: "C:\\Users\\ana" })).toBe("~\\proj and ~/x");
  });

  it("shortens long text", () => {
    expect(redact("a".repeat(50), { maxLength: 10 })).toBe("aaaaaaaaa…");
  });
});
