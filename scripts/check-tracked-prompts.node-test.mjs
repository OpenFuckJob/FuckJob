import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import {
  checkTrackedPrompts,
  extractIncludeCalls,
  stripRustComments,
} from "./check-tracked-prompts.mjs";

const REPO_ROOT = resolve(import.meta.dirname, "..");

function runGit(cwd, args) {
  return execFileSync("git", args, { cwd, encoding: "utf8" });
}

test("stripRustComments removes line and nested block comments while preserving string literals", () => {
  const src = `
    // include_str!("ignored_line_comment.md");
    /* outer /* nested include_bytes!("ignored_nested.bin") */ still comment */
    let a = "// not a comment";
    let b = r#"/* also not a comment */"#;
    let c = include_str!("real.md");
  `;
  const stripped = stripRustComments(src);
  assert.equal(stripped.includes("ignored_line_comment.md"), false);
  assert.equal(stripped.includes("ignored_nested.bin"), false);
  assert.equal(stripped.includes("// not a comment"), true);
  assert.equal(stripped.includes("/* also not a comment */"), true);
  assert.equal(stripped.includes('include_str!("real.md")'), true);
});

test("extractIncludeCalls handles single-line, multi-line, raw-string, and flags dynamic expressions", () => {
  const src = `
    const A: &str = include_str!("prompts/a.md");
    const B: &[u8] = include_bytes!(
      r#"../../../../src/assets/resource/job51.json"#
    );
    const C: &str = include_str!(
      "multi\\
       line.md"
    );
    // include_str!("fake_in_comment.md")
    const BAD: &str = include_str!(concat!("a", ".md"));
  `;
  const { calls, errors } = extractIncludeCalls(src);
  assert.equal(calls.length, 3);
  assert.deepEqual(
    calls.map((c) => [c.macro, c.path]),
    [
      ["include_str", "prompts/a.md"],
      ["include_bytes", "../../../../src/assets/resource/job51.json"],
      ["include_str", "multiline.md"],
    ],
  );
  assert.equal(errors.length, 1);
  assert.equal(errors[0].macro, "include_str");
});

test("temp git repo with .gitignore *.md catches untracked prompt and passes after git add -f (T2-CF25-05)", () => {
  const dir = mkdtempSync(join(tmpdir(), "fj-tracked-prompts-"));
  try {
    runGit(dir, ["init"]);
    runGit(dir, ["config", "user.email", "test@example.com"]);
    runGit(dir, ["config", "user.name", "Test"]);

    mkdirSync(join(dir, "src-tauri/src/agent/prompts"), { recursive: true });
    mkdirSync(join(dir, "src-tauri/src/rpa/job51"), { recursive: true });
    mkdirSync(join(dir, "src-tauri/examples"), { recursive: true });
    mkdirSync(join(dir, "src/assets/resource"), { recursive: true });

    // .gitignore ignores all *.md just like repo root
    writeFileSync(join(dir, ".gitignore"), "*.md\n", "utf8");
    writeFileSync(join(dir, "src/assets/resource/job51.json"), "{}\n", "utf8");
    writeFileSync(join(dir, "src-tauri/src/rpa/job51/native_slider.ps1"), "Write-Output 1\n", "utf8");
    writeFileSync(
      join(dir, "src-tauri/src/rpa/job51/filters.rs"),
      `pub const J: &str = include_str!("../../../../src/assets/resource/job51.json");\n`,
      "utf8",
    );
    writeFileSync(
      join(dir, "src-tauri/src/rpa/job51/mod.rs"),
      `pub const S: &[u8] = include_bytes!("native_slider.ps1");\n`,
      "utf8",
    );
    writeFileSync(
      join(dir, "src-tauri/src/agent/prompts/mod.rs"),
      `// include_str!("comment_only.md");\npub const P: &str = include_str!("new_prompt.md");\n`,
      "utf8",
    );
    writeFileSync(join(dir, "src-tauri/src/agent/prompts/new_prompt.md"), "# Prompt\n", "utf8");
    writeFileSync(join(dir, "src-tauri/src/agent/prompts/orphan.md"), "# Orphan\n", "utf8");

    runGit(dir, [
      "add",
      ".gitignore",
      "src/assets/resource/job51.json",
      "src-tauri/src/rpa/job51/native_slider.ps1",
      "src-tauri/src/rpa/job51/filters.rs",
      "src-tauri/src/rpa/job51/mod.rs",
      "src-tauri/src/agent/prompts/mod.rs",
    ]);

    const resBefore = checkTrackedPrompts(dir);
    assert.equal(resBefore.ok, false);
    assert.ok(
      resBefore.violations.some((v) => v.includes("new_prompt.md") && v.includes("NOT tracked")),
    );
    assert.ok(
      resBefore.violations.some((v) => v.includes("orphan.md") && v.includes("Orphaned")),
    );

    // Force-add tracked prompt and remove orphan
    rmSync(join(dir, "src-tauri/src/agent/prompts/orphan.md"));
    runGit(dir, ["add", "-f", "src-tauri/src/agent/prompts/new_prompt.md"]);

    const resAfter = checkTrackedPrompts(dir);
    assert.equal(resAfter.ok, true, `Unexpected violations:\n${resAfter.violations.join("\n")}`);
    assert.equal(resAfter.includeCallsChecked, 3);
    assert.equal(resAfter.promptMdCount, 1);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("Real repository verifies all include_str!/include_bytes! calls and prompt .md files (T1-CF25-03)", () => {
  const res = checkTrackedPrompts(REPO_ROOT);
  assert.equal(res.ok, true, `Unexpected violations:\n${res.violations.join("\n")}`);
  assert.ok(res.includeCallsChecked >= 22, `Expected at least 22 include calls, got ${res.includeCallsChecked}`);
  assert.ok(res.promptMdCount >= 7, `Expected at least 7 prompt .md files, got ${res.promptMdCount}`);
});
