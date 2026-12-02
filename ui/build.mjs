import { build } from "esbuild";
import { cp, mkdir, rm } from "node:fs/promises";

await rm("dist", { recursive: true, force: true });
await mkdir("dist", { recursive: true });
const page = (entry, outfile) =>
  build({
    entryPoints: [entry],
    outfile,
    bundle: true,
    sourcemap: true,
    logLevel: "warning",
    target: "es2022",
    platform: "browser",
    format: "iife",
  });
await page("src/main.ts", "dist/app.js");
// A terminal shown in a window of its own is a page of its own, without the office.
await page("src/popout.ts", "dist/term.js");
await cp("public", "dist", { recursive: true });
// The terminal's own stylesheet, served next to the app's.
await cp("node_modules/@xterm/xterm/css/xterm.css", "dist/xterm.css");
