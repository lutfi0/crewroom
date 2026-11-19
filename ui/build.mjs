import { build } from "esbuild";
import { cp, mkdir, rm } from "node:fs/promises";

await rm("dist", { recursive: true, force: true });
await mkdir("dist", { recursive: true });
await build({
  entryPoints: ["src/main.ts"],
  outfile: "dist/app.js",
  bundle: true,
  sourcemap: true,
  logLevel: "warning",
  target: "es2022",
  platform: "browser",
  format: "iife",
});
await cp("public", "dist", { recursive: true });
// The terminal's own stylesheet, served next to the app's.
await cp("node_modules/@xterm/xterm/css/xterm.css", "dist/xterm.css");
