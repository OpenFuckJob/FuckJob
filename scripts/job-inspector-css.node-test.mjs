import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import path from "node:path";

test("inspector-tabs scopes flex-collapse rules to direct AntD Tabs children only", async () => {
  const cssPath = path.resolve(process.cwd(), "src/view/job-data/style.css");
  const css = await readFile(cssPath, "utf8");

  assert.match(
    css,
    /\.inspector-tabs\s*>\s*\.ant-tabs-content-holder\b/,
    "outer inspector tabs must target only its direct .ant-tabs-content-holder child",
  );
  assert.doesNotMatch(
    css,
    /\.inspector-tabs\s+\.ant-tabs-content-holder\b/,
    "descendant combinator on .inspector-tabs collapses nested AnalysisReport tabs to 0px height",
  );
  assert.doesNotMatch(
    css,
    /\.inspector-tabs\s+\.ant-tabs-content\b/,
    "descendant combinator on .inspector-tabs .ant-tabs-content leaks height:100% into nested tabs",
  );
  assert.doesNotMatch(
    css,
    /\.inspector-tabs\s+\.ant-tabs-tabpane-active\b/,
    "descendant combinator on .inspector-tabs .ant-tabs-tabpane-active leaks height:100% into nested tabs",
  );
});

test("kanban stage pill stays single-line without vertical text wrapping", async () => {
  const cssPath = path.resolve(process.cwd(), "src/view/job-data/style.css");
  const css = await readFile(cssPath, "utf8");
  const stagePillRule = css.match(/\.job-card-stage-pill\s*\{[^}]*\}/);
  assert.ok(stagePillRule, "expected .job-card-stage-pill rule in style.css");
  assert.match(stagePillRule[0], /white-space:\s*nowrap\b/);
  assert.match(stagePillRule[0], /flex-shrink:\s*0\b/);
});
