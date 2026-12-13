// Runs the scenarios of the desk (desk.harness.ts) and of the office's rooms, visits and questions
// (office.harness.ts) and of the phone's page (phone.harness.ts) in a headless browser and prints what
// each one found.
//   node test/run.mjs            every scenario
//   node test/run.mjs quick -v   one scenario, with its timeline
// The browser's clock is run fast, so the waits inside the window (up to 90 seconds) take a moment.
import { build } from "esbuild";
import { execFile } from "node:child_process";
import { existsSync } from "node:fs";
import { cp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const out = resolve("test/out");
await rm(out, { recursive: true, force: true });
await mkdir(out, { recursive: true });
for (const [entry, file] of [["test/desk.harness.ts", "harness.js"], ["test/office.harness.ts", "office.js"], ["test/phone.harness.ts", "phone.js"]]) {
  await build({ entryPoints: [entry], outfile: join(out, file), bundle: true, logLevel: "warning", target: "es2022", platform: "browser", format: "iife" });
}
await cp("public/style.css", join(out, "style.css"));
await cp("node_modules/@xterm/xterm/css/xterm.css", join(out, "xterm.css"));
await writeFile(
  join(out, "index.html"),
  `<!doctype html><html><head><meta charset="utf-8"><link rel="stylesheet" href="xterm.css"><link rel="stylesheet" href="style.css"></head>
<body class="desk"><main><section id="desk"></section></main><pre id="result"></pre><script src="harness.js"></script></body></html>`,
);
// The office scenarios run in the app's own page, with the harness in place of the app's script.
const appPage = await readFile("public/index.html", "utf8");
await writeFile(
  join(out, "office.html"),
  appPage.replace(/<meta http-equiv="Content-Security-Policy"[^>]*>/, "").replace('<script src="app.js"></script>', '<pre id="result" hidden></pre><script src="office.js"></script>'),
);

// The phone's page as it is served, at a phone's width, with the harness in place of the computer.
await cp("remote", join(out, "phone"), { recursive: true });
const phonePage = await readFile("remote/index.html", "utf8");
await writeFile(
  join(out, "phone", "index.html"),
  phonePage.replace("</head>", "<style>body { max-width: 390px; }</style></head>").replace('<script src="format.js"></script>', '<script src="../phone.js"></script><script src="format.js"></script>'),
);

const browser = [
  process.env.CREWROOM_TEST_BROWSER,
  "C:/Program Files/Google/Chrome/Application/chrome.exe",
  "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  "/usr/bin/google-chrome",
  "/usr/bin/chromium",
].find((p) => p && existsSync(p));
if (!browser) {
  console.error("No Chrome or Edge found. Set CREWROOM_TEST_BROWSER to a Chromium browser.");
  process.exit(2);
}

const pages = { desk: pathToFileURL(join(out, "index.html")).href, office: pathToFileURL(join(out, "office.html")).href, phone: pathToFileURL(join(out, "phone", "index.html")).href };
/** Loads one scenario of a suite (or, with no name, the suite's list of scenarios). */
function load(suite, name) {
  const page = pages[suite];
  const profile = join(tmpdir(), `crewroom-${suite}-test-${process.pid}-${name || "list"}`);
  const args = ["--headless=new", "--disable-gpu", "--no-first-run", `--user-data-dir=${profile}`, "--window-size=1400,900", "--virtual-time-budget=130000", "--dump-dom", `${page}?s=${name}`];
  return new Promise((done) => {
    execFile(browser, args, { maxBuffer: 64e6, timeout: 120_000 }, (err, stdout) => {
      void rm(profile, { recursive: true, force: true }).catch(() => undefined);
      const m = /<pre id="result"([^>]*)>([\s\S]*?)<\/pre>/.exec(stdout ?? "");
      const unescape = (s) => s.replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"').replace(/&amp;/g, "&");
      const thrown = /data-error="([^"]*)"/.exec(m?.[1] ?? "")?.[1];
      let r;
      try {
        r = JSON.parse(unescape(m?.[2] ?? ""));
      } catch {
        r = { name, ok: false, problems: [`no result from the page${err ? `: ${err.message.split("\n")[0]}` : ""}`], log: [] };
      }
      if (thrown && r.problems) {
        r.ok = false;
        r.problems.push(`the page threw: ${unescape(thrown).trim()}`);
      }
      done(r);
    });
  });
}

const args = process.argv.slice(2);
const verbose = args.includes("-v");
const asked = args.filter((a) => !a.startsWith("-"));
const all = [];
for (const suite of Object.keys(pages)) {
  const names = (await load(suite, "")).names ?? [];
  if (!names.length) {
    console.error(`The ${suite} harness page did not list its scenarios.`);
    process.exit(2);
  }
  all.push(...names.map((name) => [suite, name]));
}
const picked = asked.length ? all.filter(([, name]) => asked.includes(name)) : all;
for (const a of asked) if (!all.some(([, name]) => name === a)) console.error(`No scenario is called "${a}".`);
const results = await Promise.all(picked.map(([suite, name]) => load(suite, name)));
let bad = 0;
for (const r of results) {
  console.log(`${r.ok ? "ok  " : "FAIL"} ${r.name.padEnd(16)} ${r.what ?? ""}`);
  for (const p of r.problems ?? []) console.log(`       - ${p}`);
  if (verbose || !r.ok) for (const l of r.log ?? []) console.log(`       ${l}`);
  if (!r.ok) bad++;
}
console.log(`\n${results.length - bad} of ${results.length} scenarios are fine.`);
process.exit(bad ? 1 : 0);
