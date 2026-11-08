import { createReadStream, promises as fs } from "node:fs";
import path from "node:path";
import readline from "node:readline";

export class AccessDenied extends Error {
  constructor(message: string) {
    super(message);
    this.name = "AccessDenied";
  }
}

/** File names that can hold credentials. They are never opened, even inside an allowed root. */
const DENIED_FILE_NAMES: RegExp[] = [
  /credential/i,
  /^auth\.json$/i,
  /\.key$/i,
  /\.pem$/i,
  /^\.env/i,
  /secret/i,
  /cookie/i,
];

/** Folder names that can hold credentials. Nothing below them is listed or opened. */
const DENIED_DIR_NAMES: RegExp[] = [/secret/i, /credential/i];

function isInside(child: string, root: string): boolean {
  const rel = path.relative(root, child);
  return rel === "" || (!rel.startsWith("..") && !path.isAbsolute(rel));
}

/**
 * Read-only file access limited to a fixed list of folders.
 * Every reader goes through this class, so a missed check in one reader cannot open a secret.
 */
export class SafeFs {
  private readonly roots: string[];
  readonly opened: string[] = [];

  constructor(roots: string[]) {
    this.roots = roots.map((r) => path.resolve(r));
  }

  /** Returns the absolute path when it may be read, otherwise throws AccessDenied. */
  check(p: string): string {
    const abs = path.resolve(p);
    const root = this.roots.find((r) => isInside(abs, r));
    if (!root) throw new AccessDenied(`Outside the folders Crewroom reads: ${abs}`);
    const parts = path.relative(root, abs).split(path.sep).filter(Boolean);
    const file = parts.pop();
    if (parts.some((dir) => DENIED_DIR_NAMES.some((re) => re.test(dir)))) {
      throw new AccessDenied(`Inside a folder that may hold credentials: ${abs}`);
    }
    if (file && DENIED_FILE_NAMES.some((re) => re.test(file))) {
      throw new AccessDenied(`File may hold credentials: ${abs}`);
    }
    return abs;
  }

  isAllowed(p: string): boolean {
    try {
      this.check(p);
      return true;
    } catch {
      return false;
    }
  }

  async exists(p: string): Promise<boolean> {
    try {
      await fs.access(this.check(p));
      return true;
    } catch {
      return false;
    }
  }

  /** Lists files below a folder. Denied entries and symbolic links are skipped, never opened. */
  async listFiles(dir: string, opts: { recursive?: boolean; match?: (name: string) => boolean } = {}): Promise<string[]> {
    const out: string[] = [];
    const walk = async (d: string): Promise<void> => {
      let entries;
      try {
        entries = await fs.readdir(this.check(d), { withFileTypes: true });
      } catch (e) {
        if (e instanceof AccessDenied) return;
        if ((e as NodeJS.ErrnoException).code === "ENOENT") return;
        throw e;
      }
      for (const entry of entries) {
        const full = path.join(d, entry.name);
        if (entry.isSymbolicLink() || !this.isAllowed(full)) continue;
        if (entry.isDirectory()) {
          if (opts.recursive) await walk(full);
        } else if (entry.isFile() && (!opts.match || opts.match(entry.name))) {
          out.push(full);
        }
      }
    };
    await walk(dir);
    return out.sort();
  }

  async readText(p: string): Promise<string> {
    const abs = this.check(p);
    this.opened.push(abs);
    return fs.readFile(abs, "utf8");
  }

  /** Streams a file line by line, so very large transcripts never sit in memory at once. */
  async *lines(p: string): AsyncGenerator<string> {
    const abs = this.check(p);
    this.opened.push(abs);
    const rl = readline.createInterface({ input: createReadStream(abs, { encoding: "utf8" }), crlfDelay: Infinity });
    try {
      for await (const line of rl) yield line;
    } finally {
      rl.close();
    }
  }
}
