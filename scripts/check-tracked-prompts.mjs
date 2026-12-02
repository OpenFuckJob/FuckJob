import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { dirname, extname, join, relative, resolve } from "node:path";
import { pathToFileURL } from "node:url";

/**
 * Strips Rust line comments (`//...`) and nested block comments (`/* ... *\/`)
 * while preserving string, byte-string, raw-string, and char literals.
 */
export function stripRustComments(source) {
  const len = source.length;
  let out = "";
  let i = 0;

  while (i < len) {
    const ch = source[i];
    const next = source[i + 1];

    if (ch === "/" && next === "/") {
      while (i < len && source[i] !== "\n") {
        i++;
      }
      continue;
    }

    if (ch === "/" && next === "*") {
      i += 2;
      let depth = 1;
      while (i < len && depth > 0) {
        if (source[i] === "/" && source[i + 1] === "*") {
          depth++;
          i += 2;
        } else if (source[i] === "*" && source[i + 1] === "/") {
          depth--;
          i += 2;
        } else {
          if (source[i] === "\n") out += "\n";
          i++;
        }
      }
      continue;
    }

    // Raw string: r"..." / r#"..."# / br"..." / br#"..."#
    const isByteRaw =
      ch === "b" && next === "r" && (i === 0 || !/[A-Za-z0-9_]/.test(source[i - 1]));
    const isPlainRaw = ch === "r" && (i === 0 || !/[A-Za-z0-9_]/.test(source[i - 1]));
    if (isByteRaw || isPlainRaw) {
      let j = i + (isByteRaw ? 2 : 1);
      let hashes = 0;
      while (j < len && source[j] === "#") {
        hashes++;
        j++;
      }
      if (j < len && source[j] === '"') {
        out += source.slice(i, j + 1);
        i = j + 1;
        while (i < len) {
          if (source[i] === '"') {
            let matched = true;
            for (let h = 1; h <= hashes; h++) {
              if (source[i + h] !== "#") {
                matched = false;
                break;
              }
            }
            if (matched) {
              out += source.slice(i, i + hashes + 1);
              i += hashes + 1;
              break;
            }
          }
          out += source[i];
          i++;
        }
        continue;
      }
    }

    // Standard string or byte string
    if (
      ch === '"' ||
      (ch === "b" && next === '"' && (i === 0 || !/[A-Za-z0-9_]/.test(source[i - 1])))
    ) {
      if (ch === "b") {
        out += "b";
        i++;
      }
      out += '"';
      i++;
      while (i < len) {
        if (source[i] === "\\" && i + 1 < len) {
          out += source[i] + source[i + 1];
          i += 2;
          continue;
        }
        out += source[i];
        if (source[i] === '"') {
          i++;
          break;
        }
        i++;
      }
      continue;
    }

    // Char literal (avoid lifetimes like 'a)
    if (ch === "'") {
      if (source[i + 1] === "\\" && i + 3 < len && source[i + 3] === "'") {
        out += source.slice(i, i + 4);
        i += 4;
        continue;
      }
      if (i + 2 < len && source[i + 1] !== "'" && source[i + 2] === "'") {
        out += source.slice(i, i + 3);
        i += 3;
        continue;
      }
    }

    out += ch;
    i++;
  }

  return out;
}

function unescapeRustString(rawInner) {
  let result = "";
  for (let i = 0; i < rawInner.length; i++) {
    const ch = rawInner[i];
    if (ch !== "\\") {
      result += ch;
      continue;
    }
    const next = rawInner[i + 1];
    if (next === undefined) {
      throw new Error("Trailing backslash in string literal");
    }
    if (next === "n") {
      result += "\n";
      i++;
    } else if (next === "r") {
      result += "\r";
      i++;
    } else if (next === "t") {
      result += "\t";
      i++;
    } else if (next === "\\") {
      result += "\\";
      i++;
    } else if (next === '"') {
      result += '"';
      i++;
    } else if (next === "'") {
      result += "'";
      i++;
    } else if (next === "0") {
      result += "\0";
      i++;
    } else if (next === "\n" || next === "\r") {
      // Rust string line continuation: backslash + newline + leading whitespace
      i++;
      if (next === "\r" && rawInner[i + 1] === "\n") i++;
      while (i + 1 < rawInner.length && (rawInner[i + 1] === " " || rawInner[i + 1] === "\t")) {
        i++;
      }
    } else {
      result += next;
      i++;
    }
  }
  return result;
}

function parseStaticRustStringLiteral(exprText) {
  const trimmed = exprText.trim();
  if (!trimmed) return null;

  // Raw string r#*"..."#*
  if (trimmed.startsWith("r")) {
    let i = 1;
    let hashes = 0;
    while (i < trimmed.length && trimmed[i] === "#") {
      hashes++;
      i++;
    }
    if (trimmed[i] !== '"') return null;
    const suffix = `"${"#".repeat(hashes)}`;
    if (!trimmed.endsWith(suffix) || trimmed.length < i + 1 + suffix.length) return null;
    return trimmed.slice(i + 1, trimmed.length - suffix.length);
  }

  // Standard string "..."
  if (trimmed.startsWith('"') && trimmed.endsWith('"') && trimmed.length >= 2) {
    // Ensure there isn't a second unescaped closing quote before the end
    let i = 1;
    while (i < trimmed.length - 1) {
      if (trimmed[i] === "\\") {
        i += 2;
        continue;
      }
      if (trimmed[i] === '"') {
        return null;
      }
      i++;
    }
    return unescapeRustString(trimmed.slice(1, -1));
  }

  return null;
}

/**
 * Extracts all `include_str!(...)` and `include_bytes!(...)` calls from comment-stripped Rust code.
 * Returns `{ calls: Array<{ macro, path, line, rawArg }>, errors: Array<{ macro, line, rawArg, message }> }`.
 */
export function extractIncludeCalls(rustSource) {
  const clean = stripRustComments(rustSource);
  const calls = [];
  const errors = [];
  const len = clean.length;
  let i = 0;

  function lineAt(idx) {
    let line = 1;
    for (let k = 0; k < idx; k++) {
      if (clean[k] === "\n") line++;
    }
    return line;
  }

  while (i < len) {
    const ch = clean[i];
    const next = clean[i + 1];

    // Skip raw strings
    const isByteRaw =
      ch === "b" && next === "r" && (i === 0 || !/[A-Za-z0-9_]/.test(clean[i - 1]));
    const isPlainRaw = ch === "r" && (i === 0 || !/[A-Za-z0-9_]/.test(clean[i - 1]));
    if (isByteRaw || isPlainRaw) {
      let j = i + (isByteRaw ? 2 : 1);
      let hashes = 0;
      while (j < len && clean[j] === "#") {
        hashes++;
        j++;
      }
      if (j < len && clean[j] === '"') {
        i = j + 1;
        while (i < len) {
          if (clean[i] === '"') {
            let matched = true;
            for (let h = 1; h <= hashes; h++) {
              if (clean[i + h] !== "#") {
                matched = false;
                break;
              }
            }
            if (matched) {
              i += hashes + 1;
              break;
            }
          }
          i++;
        }
        continue;
      }
    }

    // Skip normal strings
    if (
      ch === '"' ||
      (ch === "b" && next === '"' && (i === 0 || !/[A-Za-z0-9_]/.test(clean[i - 1])))
    ) {
      i += ch === "b" ? 2 : 1;
      while (i < len) {
        if (clean[i] === "\\" && i + 1 < len) {
          i += 2;
          continue;
        }
        if (clean[i] === '"') {
          i++;
          break;
        }
        i++;
      }
      continue;
    }

    // Check for include_str! or include_bytes!
    const slice = clean.slice(i, i + 16);
    const m = /^(include_str|include_bytes)\b/.exec(slice);
    if (m && (i === 0 || !/[A-Za-z0-9_]/.test(clean[i - 1]))) {
      const macroName = m[1];
      const macroLine = lineAt(i);
      let k = i + macroName.length;
      while (k < len && /\s/.test(clean[k])) k++;
      if (clean[k] === "!") {
        k++;
        while (k < len && /\s/.test(clean[k])) k++;
        const open = clean[k];
        const closeMap = { "(": ")", "[": "]", "{": "}" };
        if (closeMap[open]) {
          const close = closeMap[open];
          const argStart = k + 1;
          let depth = 1;
          k++;
          while (k < len && depth > 0) {
            if (clean[k] === '"') {
              k++;
              while (k < len) {
                if (clean[k] === "\\" && k + 1 < len) {
                  k += 2;
                  continue;
                }
                if (clean[k] === '"') {
                  k++;
                  break;
                }
                k++;
              }
              continue;
            }
            if (clean[k] === "r") {
              let rj = k + 1;
              let rh = 0;
              while (rj < len && clean[rj] === "#") {
                rh++;
                rj++;
              }
              if (rj < len && clean[rj] === '"') {
                k = rj + 1;
                while (k < len) {
                  if (clean[k] === '"') {
                    let ok = true;
                    for (let h = 1; h <= rh; h++) {
                      if (clean[k + h] !== "#") {
                        ok = false;
                        break;
                      }
                    }
                    if (ok) {
                      k += rh + 1;
                      break;
                    }
                  }
                  k++;
                }
                continue;
              }
            }
            if (clean[k] === open) depth++;
            else if (clean[k] === close) depth--;
            k++;
          }
          const rawArg = clean.slice(argStart, k - 1);
          const literal = parseStaticRustStringLiteral(rawArg);
          if (literal === null) {
            errors.push({
              macro: macroName,
              line: macroLine,
              rawArg: rawArg.trim(),
              message: `${macroName}! argument is not a static string literal`,
            });
          } else {
            calls.push({
              macro: macroName,
              path: literal,
              line: macroLine,
              rawArg: rawArg.trim(),
            });
          }
          i = k;
          continue;
        }
      }
    }

    i++;
  }

  return { calls, errors };
}

function collectRustFiles(dir) {
  if (!existsSync(dir)) return [];
  const entries = readdirSync(dir, { withFileTypes: true });
  const files = [];
  for (const entry of entries) {
    if (entry.name === "target" || entry.name === "node_modules") continue;
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      files.push(...collectRustFiles(full));
    } else if (entry.isFile() && extname(entry.name) === ".rs") {
      files.push(full);
    }
  }
  return files;
}

export function getGitTrackedFiles(repoRoot) {
  const buf = execFileSync("git", ["ls-files", "-z"], {
    cwd: repoRoot,
    encoding: "buffer",
  });
  const set = new Set();
  let start = 0;
  for (let i = 0; i < buf.length; i++) {
    if (buf[i] === 0) {
      if (i > start) {
        set.add(buf.subarray(start, i).toString("utf8").split("\\").join("/"));
      }
      start = i + 1;
    }
  }
  if (start < buf.length) {
    set.add(buf.subarray(start).toString("utf8").split("\\").join("/"));
  }
  return set;
}

export function checkTrackedPrompts(repoRoot = process.cwd()) {
  const resolvedRoot = resolve(repoRoot);
  const trackedSet = getGitTrackedFiles(resolvedRoot);
  const violations = [];

  const scanDirs = ["src-tauri/src", "src-tauri/tests", "src-tauri/examples"];
  const rsFiles = scanDirs.flatMap((d) => collectRustFiles(resolve(resolvedRoot, d))).sort();

  const allCalls = [];
  const modRsCalls = new Set();
  const modRsPath = resolve(resolvedRoot, "src-tauri/src/agent/prompts/mod.rs");

  for (const rsFile of rsFiles) {
    const relRs = relative(resolvedRoot, rsFile).split("\\").join("/");
    const text = readFileSync(rsFile, "utf8");
    const { calls, errors } = extractIncludeCalls(text);

    for (const err of errors) {
      violations.push(`${relRs}:${err.line}: ${err.message} (${err.rawArg})`);
    }

    for (const call of calls) {
      const targetAbs = resolve(dirname(rsFile), call.path);
      const targetRel = relative(resolvedRoot, targetAbs).split("\\").join("/");
      allCalls.push({
        rsFile: relRs,
        line: call.line,
        macro: call.macro,
        targetRel,
      });

      if (!existsSync(targetAbs)) {
        violations.push(`${relRs}:${call.line}: ${call.macro}! target does not exist: ${targetRel}`);
      } else if (!trackedSet.has(targetRel)) {
        violations.push(
          `${relRs}:${call.line}: ${call.macro}! target is NOT tracked by git (use git add -f): ${targetRel}`,
        );
      }

      if (rsFile === modRsPath && call.macro === "include_str") {
        modRsCalls.add(targetRel);
      }
    }
  }

  // Verify every *.md in src-tauri/src/agent/prompts/ is tracked by git AND referenced in mod.rs
  const promptsDir = resolve(resolvedRoot, "src-tauri/src/agent/prompts");
  const promptMdFiles = [];
  if (existsSync(promptsDir)) {
    for (const entry of readdirSync(promptsDir, { withFileTypes: true })) {
      if (entry.isFile() && entry.name.endsWith(".md")) {
        const absMd = join(promptsDir, entry.name);
        const relMd = relative(resolvedRoot, absMd).split("\\").join("/");
        promptMdFiles.push(relMd);
        if (!trackedSet.has(relMd)) {
          violations.push(
            `Untracked prompt markdown file (use git add -f): ${relMd}`,
          );
        }
        if (existsSync(modRsPath) && !modRsCalls.has(relMd)) {
          violations.push(
            `Orphaned prompt markdown file not referenced in src-tauri/src/agent/prompts/mod.rs: ${relMd}`,
          );
        }
      }
    }
  }

  return {
    ok: violations.length === 0,
    rsFilesScanned: rsFiles.length,
    includeCallsChecked: allCalls.length,
    promptMdCount: promptMdFiles.length,
    calls: allCalls,
    violations,
  };
}

async function main() {
  const rootDir = process.argv[2] ? resolve(process.argv[2]) : process.cwd();
  const result = checkTrackedPrompts(rootDir);
  if (!result.ok) {
    console.error(`Tracked prompt/asset guard failed (${result.violations.length} violations):`);
    for (const v of result.violations) {
      console.error(`- ${v}`);
    }
    process.exit(1);
  }
  console.log(
    `Tracked prompts/assets OK (${result.includeCallsChecked} include_str!/include_bytes! calls across ${result.rsFilesScanned} Rust files, ${result.promptMdCount} prompt .md files verified).`,
  );
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await main();
}
