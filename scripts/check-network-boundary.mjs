import { readFile, readdir } from "node:fs/promises";
import { extname, join, relative } from "node:path";
import { pathToFileURL } from "node:url";
import ts from "typescript";

const roots = [
  "src",
  "src-tauri/src",
  "src-tauri/capabilities",
  "src-tauri/tauri.conf.json",
  "src-tauri/Cargo.toml",
  "package.json",
  "build.sh",
  "site",
  ".github/workflows",
];
const ignored =
  /(?:^|\/)(?:docs|target|dist|node_modules)(?:\/|$)|(?:\.test\.|\.spec\.)|(?:^|\/)check-network-boundary\.mjs$|(?:pnpm-lock|Cargo\.lock)/;
const textExtensions = new Set([".ts", ".tsx", ".js", ".mjs", ".rs", ".json", ".yaml", ".yml", ".toml", ".sh", ""]);
const forbidden = [
  ["legacy server host", /fk\.pgthinker\.me/i],
  ["legacy API prefix", /\/prod-api\b/i],
  ["legacy auth endpoint", /\/(?:api\/)?auth\/(?:login|register|session|logout)\b/i],
  ["legacy points endpoint", /\/(?:api\/)?points(?:\/|\b)/i],
  ["legacy RPA generation endpoint", /\/rpa\/generate(?:\/|\b)/i],
  ["hardcoded DashScope search", /enable_search|dashscope[^\n]{0,100}(?:search|联网搜索)/i],
];

const ALLOWED_CONNECT_SRC = new Set([
  "ipc:",
  "http://ipc.localhost",
  "https://ipc.localhost",
]);

const REQUIRED_NONE_CSP_DIRECTIVES = [
  "object-src",
  "base-uri",
  "form-action",
  "frame-ancestors",
];

export const ALLOWED_CAPABILITY_PERMISSIONS = new Set([
  "core:app:allow-version",
  "core:event:allow-listen",
  "core:event:allow-unlisten",
  "core:resources:allow-close",
  "dialog:allow-open",
  "dialog:allow-save",
  "process:allow-restart",
  "updater:default",
  "updater:allow-check",
  "updater:allow-download",
  "updater:allow-install",
  "updater:allow-download-and-install",
]);

const FORBIDDEN_CAPABILITY_PREFIXES = [
  "opener:",
  "notification:",
  "http:",
  "shell:",
  "fs:",
];

const FORBIDDEN_CAPABILITY_DEFAULTS = new Set([
  "core:default",
  "dialog:default",
  "process:default",
  "opener:default",
  "notification:default",
]);

async function filesAt(root, path) {
  const full = join(root, path);
  try {
    const entries = await readdir(full, { withFileTypes: true });
    return (await Promise.all(entries.map((entry) => filesAt(root, join(path, entry.name))))).flat();
  } catch {
    return [path];
  }
}

export function checkTauriCsp(tauriConfContent, relPath) {
  const violations = [];
  let parsed;
  try {
    parsed = JSON.parse(tauriConfContent);
  } catch (err) {
    violations.push(`${relPath}: invalid JSON (${err instanceof Error ? err.message : String(err)})`);
    return violations;
  }

  const csp = parsed?.app?.security?.csp;
  if (typeof csp !== "string" || !csp.trim()) {
    violations.push(`${relPath}: missing app.security.csp string`);
    return violations;
  }

  const directives = new Map();
  for (const part of csp.split(";")) {
    const tokens = part.trim().split(/\s+/).filter(Boolean);
    if (tokens.length === 0) continue;
    directives.set(tokens[0].toLowerCase(), tokens.slice(1));
  }

  const defaultSrc = directives.get("default-src");
  if (!defaultSrc || defaultSrc.length !== 1 || defaultSrc[0] !== "'self'") {
    violations.push(
      `${relPath}: app.security.csp default-src must be strictly "'self'" (got ${JSON.stringify(defaultSrc ?? null)})`,
    );
  }

  const connectSrc = directives.get("connect-src");
  if (!connectSrc || connectSrc.length === 0) {
    violations.push(`${relPath}: app.security.csp missing connect-src directive`);
  } else {
    for (const token of connectSrc) {
      if (!ALLOWED_CONNECT_SRC.has(token)) {
        violations.push(
          `${relPath}: app.security.csp connect-src contains non-IPC origin "${token}"`,
        );
      }
    }
  }

  for (const directive of REQUIRED_NONE_CSP_DIRECTIVES) {
    const values = directives.get(directive);
    if (!values || values.length !== 1 || values[0] !== "'none'") {
      violations.push(
        `${relPath}: app.security.csp ${directive} must be strictly "'none'" (got ${JSON.stringify(values ?? null)})`,
      );
    }
  }

  return violations;
}

export function checkTauriCapabilities(capContent, relPath) {
  const violations = [];
  let parsed;
  try {
    parsed = JSON.parse(capContent);
  } catch (err) {
    violations.push(`${relPath}: invalid JSON (${err instanceof Error ? err.message : String(err)})`);
    return violations;
  }

  if (parsed?.remote !== undefined && parsed.remote !== null) {
    violations.push(`${relPath}: remote URL capability is forbidden in local-first app`);
  }

  const permissions = parsed?.permissions;
  if (!Array.isArray(permissions) || permissions.length === 0) {
    violations.push(`${relPath}: permissions must be a non-empty array`);
    return violations;
  }

  for (const entry of permissions) {
    const perm =
      typeof entry === "string"
        ? entry
        : entry && typeof entry === "object" && typeof entry.identifier === "string"
          ? entry.identifier
          : null;

    if (!perm) {
      violations.push(`${relPath}: invalid capability permission entry ${JSON.stringify(entry)}`);
      continue;
    }

    if (FORBIDDEN_CAPABILITY_DEFAULTS.has(perm)) {
      violations.push(`${relPath}: overly broad capability permission "${perm}" is forbidden`);
      continue;
    }

    if (FORBIDDEN_CAPABILITY_PREFIXES.some((prefix) => perm.startsWith(prefix))) {
      violations.push(`${relPath}: disallowed plugin capability permission "${perm}"`);
      continue;
    }

    if (typeof entry !== "string" || !ALLOWED_CAPABILITY_PERMISSIONS.has(perm)) {
      violations.push(
        `${relPath}: capability permission "${perm}" is outside the least-privilege allowlist`,
      );
    }
  }

  return violations;
}

function unwrapExpr(node) {
  let expr = node;
  while (
    expr &&
    (ts.isParenthesizedExpression(expr) ||
      ts.isAsExpression(expr) ||
      ts.isTypeAssertionExpression(expr) ||
      ts.isSatisfiesExpression(expr) ||
      ts.isNonNullExpression(expr))
  ) {
    expr = expr.expression;
  }
  return expr;
}

function formatCallee(node) {
  const expr = unwrapExpr(node);
  if (ts.isIdentifier(expr)) return expr.text;
  if (ts.isPropertyAccessExpression(expr)) {
    const left = formatCallee(expr.expression);
    return left ? `${left}.${expr.name.text}` : expr.name.text;
  }
  return "";
}

function getStaticKey(node) {
  const expr = unwrapExpr(node);
  if (!expr) return null;
  if (ts.isStringLiteral(expr) || ts.isNoSubstitutionTemplateLiteral(expr)) {
    return expr.text;
  }
  return null;
}

function classifyGlobalExpr(node, aliasKinds) {
  const expr = unwrapExpr(node);
  if (!expr) return null;
  if (ts.isIdentifier(expr)) {
    if (expr.text === "window" || expr.text === "globalThis" || expr.text === "self") {
      return "window";
    }
    if (expr.text === "navigator") return "navigator";
    if (expr.text === "axios") return "axios";
    return aliasKinds.get(expr.text) ?? null;
  }
  if (ts.isPropertyAccessExpression(expr)) {
    const leftKind = classifyGlobalExpr(expr.expression, aliasKinds);
    const prop = expr.name.text;
    if (leftKind === "window") {
      if (prop === "navigator") return "navigator";
      if (prop === "window" || prop === "globalThis" || prop === "self") return "window";
    }
    return null;
  }
  if (ts.isElementAccessExpression(expr)) {
    const leftKind = classifyGlobalExpr(expr.expression, aliasKinds);
    const prop = expr.argumentExpression ? getStaticKey(expr.argumentExpression) : null;
    if (leftKind === "window") {
      if (prop === "navigator") return "navigator";
      if (prop === "window" || prop === "globalThis" || prop === "self") return "window";
    }
    return null;
  }
  if (ts.isConditionalExpression(expr)) {
    return (
      classifyGlobalExpr(expr.whenTrue, aliasKinds) ??
      classifyGlobalExpr(expr.whenFalse, aliasKinds)
    );
  }
  if (ts.isBinaryExpression(expr)) {
    const op = expr.operatorToken.kind;
    if (op === ts.SyntaxKind.BarBarToken || op === ts.SyntaxKind.QuestionQuestionToken) {
      return (
        classifyGlobalExpr(expr.left, aliasKinds) ??
        classifyGlobalExpr(expr.right, aliasKinds)
      );
    }
    if (op === ts.SyntaxKind.AmpersandAmpersandToken) {
      return classifyGlobalExpr(expr.right, aliasKinds);
    }
  }
  return null;
}

function collectGlobalAliases(sourceFile) {
  const aliasKinds = new Map();
  let changed = true;
  let passes = 0;
  while (changed && passes < 8) {
    changed = false;
    passes++;
    function visitAlias(node) {
      if ((ts.isVariableDeclaration(node) || ts.isParameter(node)) && node.initializer) {
        const kind = classifyGlobalExpr(node.initializer, aliasKinds);
        if (kind) {
          if (ts.isIdentifier(node.name)) {
            if (!aliasKinds.has(node.name.text)) {
              aliasKinds.set(node.name.text, kind);
              changed = true;
            }
          } else if (ts.isObjectBindingPattern(node.name)) {
            for (const el of node.name.elements) {
              if (!ts.isBindingElement(el) || !ts.isIdentifier(el.name)) continue;
              let propName = null;
              if (!el.propertyName) {
                propName = el.name.text;
              } else if (ts.isIdentifier(el.propertyName) || ts.isStringLiteral(el.propertyName)) {
                propName = el.propertyName.text;
              } else if (ts.isComputedPropertyName(el.propertyName)) {
                propName = getStaticKey(el.propertyName.expression);
              }
              if (kind === "window") {
                if (propName === "navigator" && !aliasKinds.has(el.name.text)) {
                  aliasKinds.set(el.name.text, "navigator");
                  changed = true;
                } else if (
                  (propName === "window" || propName === "globalThis" || propName === "self") &&
                  !aliasKinds.has(el.name.text)
                ) {
                  aliasKinds.set(el.name.text, "window");
                  changed = true;
                }
              }
            }
          }
        }
      } else if (
        ts.isBinaryExpression(node) &&
        node.operatorToken.kind === ts.SyntaxKind.EqualsToken &&
        ts.isIdentifier(node.left)
      ) {
        const kind = classifyGlobalExpr(node.right, aliasKinds);
        if (kind && !aliasKinds.has(node.left.text)) {
          aliasKinds.set(node.left.text, kind);
          changed = true;
        }
      }
      ts.forEachChild(node, visitAlias);
    }
    visitAlias(sourceFile);
  }
  return aliasKinds;
}

export function checkFrontendRawNetworkCalls(content, relPath) {
  const violations = [];
  const sourceFile = ts.createSourceFile(
    relPath,
    content,
    ts.ScriptTarget.Latest,
    true,
    relPath.endsWith(".ts") || relPath.endsWith(".mjs") ? ts.ScriptKind.TS : ts.ScriptKind.TSX,
  );

  for (const stmt of sourceFile.statements) {
    if (
      ts.isImportDeclaration(stmt) &&
      ts.isStringLiteral(stmt.moduleSpecifier) &&
      (stmt.moduleSpecifier.text === "axios" || stmt.moduleSpecifier.text.startsWith("axios/"))
    ) {
      const line = sourceFile.getLineAndCharacterOfPosition(stmt.getStart(sourceFile)).line + 1;
      violations.push(`${relPath}:${line}: forbidden axios import in frontend runtime`);
    } else if (
      ts.isExportDeclaration(stmt) &&
      !stmt.isTypeOnly &&
      stmt.moduleSpecifier &&
      ts.isStringLiteral(stmt.moduleSpecifier) &&
      (stmt.moduleSpecifier.text === "axios" || stmt.moduleSpecifier.text.startsWith("axios/"))
    ) {
      const line = sourceFile.getLineAndCharacterOfPosition(stmt.getStart(sourceFile)).line + 1;
      violations.push(`${relPath}:${line}: forbidden axios re-export in frontend runtime`);
    } else if (
      ts.isImportEqualsDeclaration(stmt) &&
      !stmt.isTypeOnly &&
      ts.isExternalModuleReference(stmt.moduleReference)
    ) {
      const modExpr = unwrapExpr(stmt.moduleReference.expression);
      if (
        modExpr &&
        (ts.isStringLiteral(modExpr) || ts.isNoSubstitutionTemplateLiteral(modExpr)) &&
        (modExpr.text === "axios" || modExpr.text.startsWith("axios/"))
      ) {
        const line = sourceFile.getLineAndCharacterOfPosition(stmt.getStart(sourceFile)).line + 1;
        violations.push(`${relPath}:${line}: forbidden axios import=require in frontend runtime`);
      }
    }
  }

  const aliasKinds = collectGlobalAliases(sourceFile);

  function checkGlobalDestructuring(patternNode, initExpr) {
    const initKind = classifyGlobalExpr(initExpr, aliasKinds);
    if (!initKind) return;
    const targetLabel = formatCallee(initExpr) || initKind;
    if (ts.isObjectBindingPattern(patternNode)) {
      for (const el of patternNode.elements) {
        if (!ts.isBindingElement(el)) continue;
        let propName = null;
        if (!el.propertyName) {
          if (ts.isIdentifier(el.name)) propName = el.name.text;
        } else if (ts.isIdentifier(el.propertyName) || ts.isStringLiteral(el.propertyName)) {
          propName = el.propertyName.text;
        } else if (ts.isComputedPropertyName(el.propertyName)) {
          propName = getStaticKey(el.propertyName.expression);
          if (propName === null) {
            const line = sourceFile.getLineAndCharacterOfPosition(el.getStart(sourceFile)).line + 1;
            violations.push(
              `${relPath}:${line}: forbidden computed destructuring on "${targetLabel}" in src/`,
            );
            continue;
          }
        }
        if (propName === "fetch" || propName === "XMLHttpRequest" || propName === "sendBeacon") {
          const line = sourceFile.getLineAndCharacterOfPosition(el.getStart(sourceFile)).line + 1;
          violations.push(
            `${relPath}:${line}: forbidden raw network destructuring "${propName}" from "${targetLabel}" in src/`,
          );
        }
      }
    } else if (ts.isObjectLiteralExpression(patternNode)) {
      for (const prop of patternNode.properties) {
        let propName = null;
        if (ts.isShorthandPropertyAssignment(prop)) {
          propName = prop.name.text;
        } else if (ts.isPropertyAssignment(prop)) {
          if (ts.isIdentifier(prop.name) || ts.isStringLiteral(prop.name)) {
            propName = prop.name.text;
          } else if (ts.isComputedPropertyName(prop.name)) {
            propName = getStaticKey(prop.name.expression);
            if (propName === null) {
              const line =
                sourceFile.getLineAndCharacterOfPosition(prop.getStart(sourceFile)).line + 1;
              violations.push(
                `${relPath}:${line}: forbidden computed destructuring on "${targetLabel}" in src/`,
              );
              continue;
            }
          }
        }
        if (propName === "fetch" || propName === "XMLHttpRequest" || propName === "sendBeacon") {
          const line = sourceFile.getLineAndCharacterOfPosition(prop.getStart(sourceFile)).line + 1;
          violations.push(
            `${relPath}:${line}: forbidden raw network destructuring "${propName}" from "${targetLabel}" in src/`,
          );
        }
      }
    }
  }

  function visit(node) {
    if ((ts.isVariableDeclaration(node) || ts.isParameter(node)) && node.initializer && ts.isObjectBindingPattern(node.name)) {
      checkGlobalDestructuring(node.name, node.initializer);
    }
    if (
      ts.isBinaryExpression(node) &&
      node.operatorToken.kind === ts.SyntaxKind.EqualsToken &&
      ts.isObjectLiteralExpression(node.left)
    ) {
      checkGlobalDestructuring(node.left, node.right);
    }

    if (ts.isElementAccessExpression(node)) {
      const target = unwrapExpr(node.expression);
      const targetChain = formatCallee(target);
      const targetKind = classifyGlobalExpr(target, aliasKinds);
      const propKey = node.argumentExpression ? getStaticKey(node.argumentExpression) : null;
      if (targetKind !== null) {
        const displayTarget = targetChain || targetKind;
        const line = sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile)).line + 1;
        if (propKey === null) {
          violations.push(
            `${relPath}:${line}: forbidden computed element access on "${displayTarget}[...]" in src/`,
          );
        } else if (targetKind === "axios") {
          violations.push(
            `${relPath}:${line}: forbidden raw network reference "${displayTarget}[${JSON.stringify(propKey)}]" in src/`,
          );
        } else if (targetKind === "window" && (propKey === "fetch" || propKey === "XMLHttpRequest")) {
          violations.push(
            `${relPath}:${line}: forbidden raw network reference "${displayTarget}[${JSON.stringify(propKey)}]" in src/`,
          );
        } else if (targetKind === "navigator" && propKey === "sendBeacon") {
          violations.push(
            `${relPath}:${line}: forbidden raw network reference "${displayTarget}[${JSON.stringify(propKey)}]" in src/`,
          );
        }
      }
    }

    if (ts.isPropertyAccessExpression(node)) {
      const objKind = classifyGlobalExpr(node.expression, aliasKinds);
      const propName = node.name.text;
      const isForbiddenNetProp =
        propName === "fetch" ||
        propName === "sendBeacon" ||
        (objKind === "window" && propName === "XMLHttpRequest") ||
        objKind === "axios";
      if (isForbiddenNetProp) {
        const p = node.parent;
        const isDirectCall = ts.isCallExpression(p) && unwrapExpr(p.expression) === node;
        const isDirectNew = ts.isNewExpression(p) && unwrapExpr(p.expression) === node;
        if (!isDirectCall && !isDirectNew) {
          const line = sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile)).line + 1;
          const chain = formatCallee(node) || `${objKind}.${propName}`;
          violations.push(
            `${relPath}:${line}: forbidden raw network alias/reference "${chain}" in src/`,
          );
        }
      }
    }

    if (
      ts.isIdentifier(node) &&
      (node.text === "fetch" || node.text === "axios" || node.text === "XMLHttpRequest")
    ) {
      const p = node.parent;
      const isImportDecl =
        ts.isImportSpecifier(p) || ts.isImportClause(p) || ts.isNamespaceImport(p);
      const isDeclOrKey =
        (ts.isVariableDeclaration(p) && p.name === node) ||
        (ts.isFunctionDeclaration(p) && p.name === node) ||
        (ts.isParameter(p) && p.name === node) ||
        (ts.isTypeAliasDeclaration(p) && p.name === node) ||
        (ts.isInterfaceDeclaration(p) && p.name === node) ||
        (ts.isPropertyAssignment(p) && p.name === node) ||
        (ts.isPropertyAccessExpression(p) && p.name === node) ||
        (ts.isMethodDeclaration(p) && p.name === node) ||
        (ts.isMethodSignature(p) && p.name === node) ||
        (ts.isPropertySignature(p) && p.name === node);
      const isDirectCall = ts.isCallExpression(p) && unwrapExpr(p.expression) === node;
      const isDirectNew = ts.isNewExpression(p) && unwrapExpr(p.expression) === node;
      if (!isImportDecl && !isDeclOrKey && !isDirectCall && !isDirectNew) {
        const line = sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile)).line + 1;
        violations.push(
          `${relPath}:${line}: forbidden raw network alias/reference "${node.text}" in src/`,
        );
      }
    }

    if (ts.isCallExpression(node)) {
      const calleeExpr = unwrapExpr(node.expression);
      const callee = formatCallee(calleeExpr);
      if (
        (calleeExpr.kind === ts.SyntaxKind.ImportKeyword || callee === "require") &&
        node.arguments[0]
      ) {
        const arg0 = unwrapExpr(node.arguments[0]);
        if (
          (ts.isStringLiteral(arg0) || ts.isNoSubstitutionTemplateLiteral(arg0)) &&
          (arg0.text === "axios" || arg0.text.startsWith("axios/"))
        ) {
          const line = sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile)).line + 1;
          violations.push(`${relPath}:${line}: forbidden axios dynamic import/require in src/`);
        }
      }
      const isForbiddenCall =
        callee === "fetch" ||
        callee === "axios" ||
        callee.startsWith("axios.") ||
        (ts.isPropertyAccessExpression(calleeExpr) &&
          (calleeExpr.name.text === "fetch" ||
            calleeExpr.name.text === "sendBeacon" ||
            classifyGlobalExpr(calleeExpr.expression, aliasKinds) === "axios"));
      if (isForbiddenCall) {
        const line = sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile)).line + 1;
        violations.push(`${relPath}:${line}: forbidden raw network call "${callee || "network"}()" in src/`);
      }
    }

    if (ts.isNewExpression(node)) {
      const ctorExpr = unwrapExpr(node.expression);
      const ctor = formatCallee(ctorExpr);
      if (
        ctor === "XMLHttpRequest" ||
        (ts.isPropertyAccessExpression(ctorExpr) &&
          ctorExpr.name.text === "XMLHttpRequest" &&
          classifyGlobalExpr(ctorExpr.expression, aliasKinds) === "window")
      ) {
        const line = sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile)).line + 1;
        violations.push(`${relPath}:${line}: forbidden XMLHttpRequest instantiation in src/`);
      }
    }
    ts.forEachChild(node, visit);
  }
  visit(sourceFile);
  return violations;
}

export async function checkNetworkBoundary(root = process.cwd()) {
  const files = (await Promise.all(roots.map((r) => filesAt(root, r))))
    .flat()
    .filter((file) => !ignored.test(file) && textExtensions.has(extname(file)));

  const violations = [];
  for (const file of files) {
    const relPath = relative(root, join(root, file)).split("\\").join("/");
    const content = await readFile(join(root, file), "utf8");
    for (const [label, pattern] of forbidden) {
      if (pattern.test(content)) violations.push(`${relPath}: ${label}`);
    }
    if (relPath === "src-tauri/tauri.conf.json") {
      violations.push(...checkTauriCsp(content, relPath));
    }
    if (relPath.startsWith("src-tauri/capabilities/") && relPath.endsWith(".json")) {
      violations.push(...checkTauriCapabilities(content, relPath));
    }
    if (
      relPath.startsWith("src/") &&
      !relPath.startsWith("src/test/") &&
      !relPath.startsWith("src/types/") &&
      /\.(?:ts|tsx|js|mjs)$/.test(relPath)
    ) {
      violations.push(...checkFrontendRawNetworkCalls(content, relPath));
    }
  }

  return { ok: violations.length === 0, fileCount: files.length, violations };
}

async function main() {
  const res = await checkNetworkBoundary(process.cwd());
  if (!res.ok) {
    console.error(`Runtime network boundary violations:\n${res.violations.join("\n")}`);
    process.exit(1);
  }
  console.log(
    `Network boundary OK (${res.fileCount} runtime files scanned, CSP, capabilities & zero-fetch verified).`,
  );
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await main();
}
