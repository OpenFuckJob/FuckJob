import { existsSync, readFileSync } from "node:fs";
import { dirname, isAbsolute, relative, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import ts from "typescript";

export const ALLOWED_INVOKE_COMMANDS = new Set([
  "chat_messages_by_job",
  "draft_followup_message",
  "draft_followup_result",
  "job_open_source",
  "job_update_crm",
]);

const FORBIDDEN_FRONTEND_CMD_LITERALS = new Set([
  "start_job_task",
  "reply_unread",
  "polling_reply",
  "job_hunting",
  "periodic_job_hunting",
  "position_say_hello",
  "send_text",
  "send_resume",
]);

const FORBIDDEN_IMPORT_RE = /(?:rpa|task|workspace)/i;

const BACKEND_FORBIDDEN_SYMBOLS = [
  ["crate::rpa", /\bcrate::rpa\b/],
  ["rpa::", /(?<![A-Za-z0-9_])rpa::/],
  ["crate::browser", /\bcrate::browser\b/],
  ["browser::", /(?<![A-Za-z0-9_])browser::/],
  ["TaskBrowserLease", /\bTaskBrowserLease\b/],
  ["ScopedTab", /\bScopedTab\b/],
  ["new_stealth_tab", /\bnew_stealth_tab\b/],
  ["BOSS_SEND", /\bBOSS_SEND\b/],
  ["run_liepin_send", /\brun_liepin_send\b/],
  ["run_flow", /\brun_flow\b/],
  ["send_text", /\bsend_text\b/],
  ["send_message", /\bsend_message\b/],
  ["send_resume", /\bsend_resume\b/],
  ["position_say_hello", /\bposition_say_hello\b/],
  ["reply_unread", /\breply_unread\b/],
  ["JOB_TASK_MANAGER", /\bJOB_TASK_MANAGER\b/],
  ["start_job_task", /\bstart_job_task\b/],
  ["auto_reply_log_dao", /\bauto_reply_log_dao\b/],
  ["processed_job_dao", /\bprocessed_job_dao\b/],
  ["click(", /\bclick\s*\(/],
  ["run_js", /\brun_js\b/],
  ["reqwest::Client", /\breqwest::Client\b/],
];

function unwrapExpr(node) {
  let current = node;
  while (
    current &&
    (ts.isParenthesizedExpression(current) ||
      ts.isAsExpression(current) ||
      ts.isTypeAssertionExpression(current) ||
      ts.isSatisfiesExpression(current) ||
      ts.isNonNullExpression(current))
  ) {
    current = current.expression;
  }
  return current;
}

function getLine(sourceFile, node) {
  return sourceFile.getLineAndCharacterOfPosition(node.getStart(sourceFile)).line + 1;
}

function resolveTsModule(specifier, fromFile, rootDir) {
  let base;
  if (specifier.startsWith("@/")) {
    base = resolve(rootDir, "src", specifier.slice(2));
  } else if (specifier.startsWith("./") || specifier.startsWith("../")) {
    const absFrom = isAbsolute(fromFile) ? fromFile : resolve(rootDir, fromFile);
    base = resolve(dirname(absFrom), specifier);
  } else {
    return null;
  }

  const candidates = [
    base,
    `${base}.ts`,
    `${base}.tsx`,
    resolve(base, "index.ts"),
    resolve(base, "index.tsx"),
  ];
  for (const candidate of candidates) {
    if (existsSync(candidate) && /\.(?:ts|tsx)$/.test(candidate)) {
      return candidate;
    }
  }
  return null;
}

function isTypesPath(absPath, rootDir) {
  const rel = relative(rootDir, absPath).split("\\").join("/");
  return rel.startsWith("src/types/") || /(?:^|\/)types\//.test(rel);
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

export function scanFrontendModuleSource(sourceText, filePath, rootDir = process.cwd()) {
  const sourceFile = ts.createSourceFile(
    filePath,
    sourceText,
    ts.ScriptTarget.Latest,
    true,
    filePath.endsWith(".ts") ? ts.ScriptKind.TS : ts.ScriptKind.TSX,
  );
  const violations = [];
  const nextFiles = [];
  const trackedInvokeNames = new Set();
  const trackedCoreNamespaces = new Set();

  // First pass: collect imports and re-exports
  for (const stmt of sourceFile.statements) {
    if (ts.isImportDeclaration(stmt) && ts.isStringLiteral(stmt.moduleSpecifier)) {
      const spec = stmt.moduleSpecifier.text;
      const clause = stmt.importClause;
      if (clause?.isTypeOnly) continue;

      if (clause) {
        const hasRuntimeNamedBinding =
          !clause.namedBindings ||
          ts.isNamespaceImport(clause.namedBindings) ||
          (ts.isNamedImports(clause.namedBindings) &&
            clause.namedBindings.elements.some((el) => !el.isTypeOnly));

        if (!clause.name && !hasRuntimeNamedBinding) {
          continue;
        }
      }

      if (FORBIDDEN_IMPORT_RE.test(spec)) {
        violations.push(`${filePath}:${getLine(sourceFile, stmt)}: forbidden import "${spec}"`);
      }
      if (spec === "axios" || spec.startsWith("axios/")) {
        violations.push(`${filePath}:${getLine(sourceFile, stmt)}: forbidden network import "${spec}"`);
      }

      if (spec === "@tauri-apps/api/core") {
        if (clause?.name) {
          trackedCoreNamespaces.add(clause.name.text);
        }
        if (clause?.namedBindings) {
          if (ts.isNamedImports(clause.namedBindings)) {
            for (const el of clause.namedBindings.elements) {
              if (el.isTypeOnly) continue;
              const imported = el.propertyName?.text ?? el.name.text;
              if (imported === "invoke") {
                trackedInvokeNames.add(el.name.text);
              }
            }
          } else if (ts.isNamespaceImport(clause.namedBindings)) {
            trackedCoreNamespaces.add(clause.namedBindings.name.text);
          }
        }
      } else {
        const resolved = resolveTsModule(spec, filePath, rootDir);
        if (resolved && !isTypesPath(resolved, rootDir)) {
          nextFiles.push(resolved);
        }
      }
    } else if (
      ts.isExportDeclaration(stmt) &&
      !stmt.isTypeOnly &&
      stmt.moduleSpecifier &&
      ts.isStringLiteral(stmt.moduleSpecifier)
    ) {
      const isAllTypeOnlyNamed =
        stmt.exportClause &&
        ts.isNamedExports(stmt.exportClause) &&
        stmt.exportClause.elements.length > 0 &&
        stmt.exportClause.elements.every((el) => el.isTypeOnly);
      if (!isAllTypeOnlyNamed) {
        const spec = stmt.moduleSpecifier.text;
        if (spec === "@tauri-apps/api/core") {
          violations.push(
            `${filePath}:${getLine(sourceFile, stmt)}: forbidden re-export of "@tauri-apps/api/core"`,
          );
        }
        if (FORBIDDEN_IMPORT_RE.test(spec)) {
          violations.push(`${filePath}:${getLine(sourceFile, stmt)}: forbidden re-export "${spec}"`);
        }
        if (spec === "axios" || spec.startsWith("axios/")) {
          violations.push(`${filePath}:${getLine(sourceFile, stmt)}: forbidden network re-export "${spec}"`);
        }
        const resolved = resolveTsModule(spec, filePath, rootDir);
        if (resolved && !isTypesPath(resolved, rootDir)) {
          nextFiles.push(resolved);
        }
      }
    } else if (ts.isImportEqualsDeclaration(stmt) && !stmt.isTypeOnly) {
      if (ts.isExternalModuleReference(stmt.moduleReference)) {
        const modExpr = unwrapExpr(stmt.moduleReference.expression);
        if (!modExpr || (!ts.isStringLiteral(modExpr) && !ts.isNoSubstitutionTemplateLiteral(modExpr))) {
          violations.push(
            `${filePath}:${getLine(sourceFile, stmt)}: import=require must use a static string literal`,
          );
        } else {
          const spec = modExpr.text;
          if (spec === "@tauri-apps/api/core") {
            violations.push(
              `${filePath}:${getLine(sourceFile, stmt)}: import=require of "@tauri-apps/api/core" is forbidden`,
            );
            if (ts.isIdentifier(stmt.name)) {
              trackedCoreNamespaces.add(stmt.name.text);
            }
          } else {
            if (FORBIDDEN_IMPORT_RE.test(spec)) {
              violations.push(`${filePath}:${getLine(sourceFile, stmt)}: forbidden import "${spec}"`);
            }
            if (spec === "axios" || spec.startsWith("axios/")) {
              violations.push(`${filePath}:${getLine(sourceFile, stmt)}: forbidden network import "${spec}"`);
            }
            const resolved = resolveTsModule(spec, filePath, rootDir);
            if (resolved && !isTypesPath(resolved, rootDir)) {
              nextFiles.push(resolved);
            }
          }
        }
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
            violations.push(
              `${filePath}:${getLine(sourceFile, el)}: forbidden computed destructuring on "${targetLabel}"`,
            );
            continue;
          }
        }
        if (propName === "fetch" || propName === "XMLHttpRequest" || propName === "sendBeacon") {
          violations.push(
            `${filePath}:${getLine(sourceFile, el)}: forbidden network destructuring "${propName}" from "${targetLabel}"`,
          );
        } else if (propName === "__TAURI_INTERNALS__") {
          violations.push(
            `${filePath}:${getLine(sourceFile, el)}: forbidden __TAURI_INTERNALS__ access`,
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
              violations.push(
                `${filePath}:${getLine(sourceFile, prop)}: forbidden computed destructuring on "${targetLabel}"`,
              );
              continue;
            }
          }
        }
        if (propName === "fetch" || propName === "XMLHttpRequest" || propName === "sendBeacon") {
          violations.push(
            `${filePath}:${getLine(sourceFile, prop)}: forbidden network destructuring "${propName}" from "${targetLabel}"`,
          );
        } else if (propName === "__TAURI_INTERNALS__") {
          violations.push(
            `${filePath}:${getLine(sourceFile, prop)}: forbidden __TAURI_INTERNALS__ access`,
          );
        }
      }
    }
  }

  function visit(node) {
    // Reject non-call reference / alias escape of tracked `invoke`
    if (ts.isIdentifier(node) && trackedInvokeNames.has(node.text)) {
      const p = node.parent;
      const isImportDecl =
        ts.isImportSpecifier(p) ||
        ts.isImportClause(p) ||
        ts.isNamespaceImport(p) ||
        ts.isImportEqualsDeclaration(p);
      const isPropertyKeyOnly =
        (ts.isPropertyAssignment(p) && p.name === node) ||
        (ts.isPropertyAccessExpression(p) && p.name === node) ||
        (ts.isMethodDeclaration(p) && p.name === node) ||
        (ts.isPropertySignature(p) && p.name === node);
      const isDirectCall = ts.isCallExpression(p) && p.expression === node;
      if (!isImportDecl && !isPropertyKeyOnly && !isDirectCall) {
        violations.push(
          `${filePath}:${getLine(sourceFile, node)}: disallowed invoke alias/reference escape "${node.text}"`,
        );
      }
    }

    // Reject non-PropertyAccessExpression-call reference / destructuring / alias of tracked core namespace
    if (ts.isIdentifier(node) && trackedCoreNamespaces.has(node.text)) {
      const p = node.parent;
      const isImportDecl =
        ts.isImportSpecifier(p) ||
        ts.isImportClause(p) ||
        ts.isNamespaceImport(p) ||
        ts.isImportEqualsDeclaration(p);
      const isPropertyKeyOnly =
        (ts.isPropertyAssignment(p) && p.name === node) ||
        (ts.isPropertyAccessExpression(p) && p.name === node) ||
        (ts.isMethodDeclaration(p) && p.name === node) ||
        (ts.isPropertySignature(p) && p.name === node);
      const isPropertyAccessCall =
        ts.isPropertyAccessExpression(p) &&
        p.expression === node &&
        ts.isCallExpression(p.parent) &&
        p.parent.expression === p;
      const isCoreInvokeNonCall =
        ts.isPropertyAccessExpression(p) &&
        p.expression === node &&
        p.name.text === "invoke";
      if (!isImportDecl && !isPropertyKeyOnly && !isPropertyAccessCall && !isCoreInvokeNonCall) {
        violations.push(
          `${filePath}:${getLine(sourceFile, node)}: disallowed core namespace alias/reference escape "${node.text}"`,
        );
      }
    }

    if (
      ts.isPropertyAccessExpression(node) &&
      ts.isIdentifier(node.expression) &&
      trackedCoreNamespaces.has(node.expression.text) &&
      node.name.text === "invoke"
    ) {
      const p = node.parent;
      const isDirectCall = ts.isCallExpression(p) && p.expression === node;
      if (!isDirectCall) {
        violations.push(
          `${filePath}:${getLine(sourceFile, node)}: disallowed invoke alias/reference escape "${node.expression.text}.invoke"`,
        );
      }
    }

    // Reject destructuring network primitives or __TAURI_INTERNALS__ from window/globalThis/self/navigator/aliases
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

    // Reject __TAURI_INTERNALS__ identifier access (outside PropertyAccessExpression.name and BindingElement handled separately)
    if (ts.isIdentifier(node) && node.text === "__TAURI_INTERNALS__") {
      const p = node.parent;
      const isPropAccessName = ts.isPropertyAccessExpression(p) && p.name === node;
      const isBinding = ts.isBindingElement(p);
      if (!isPropAccessName && !isBinding) {
        violations.push(
          `${filePath}:${getLine(sourceFile, node)}: forbidden __TAURI_INTERNALS__ access`,
        );
      }
    }

    // Reject bracket/element access on core namespace or forbidden network globals/aliases
    if (ts.isElementAccessExpression(node)) {
      const target = unwrapExpr(node.expression);
      if (ts.isIdentifier(target) && trackedCoreNamespaces.has(target.text)) {
        violations.push(
          `${filePath}:${getLine(sourceFile, node)}: disallowed element access on core namespace "${target.text}"`,
        );
      }
      const targetChain = formatCallee(target);
      const targetKind = classifyGlobalExpr(target, aliasKinds);
      const propKey = node.argumentExpression ? getStaticKey(node.argumentExpression) : null;
      if (propKey === "__TAURI_INTERNALS__") {
        violations.push(
          `${filePath}:${getLine(sourceFile, node)}: forbidden __TAURI_INTERNALS__ access`,
        );
      }
      if (targetKind !== null) {
        const displayTarget = targetChain || targetKind;
        if (propKey === null) {
          violations.push(
            `${filePath}:${getLine(sourceFile, node)}: forbidden computed element access on "${displayTarget}[...]"`,
          );
        } else if (targetKind === "axios") {
          violations.push(
            `${filePath}:${getLine(sourceFile, node)}: forbidden network alias/reference escape "${displayTarget}[${JSON.stringify(propKey)}]"`,
          );
        } else if (targetKind === "window" && (propKey === "fetch" || propKey === "XMLHttpRequest")) {
          violations.push(
            `${filePath}:${getLine(sourceFile, node)}: forbidden network alias/reference escape "${displayTarget}[${JSON.stringify(propKey)}]"`,
          );
        } else if (targetKind === "navigator" && propKey === "sendBeacon") {
          violations.push(
            `${filePath}:${getLine(sourceFile, node)}: forbidden network alias/reference escape "${displayTarget}[${JSON.stringify(propKey)}]"`,
          );
        }
      }
    }

    // Reject __TAURI_INTERNALS__ & non-call property reference / alias escape for network primitives
    if (ts.isPropertyAccessExpression(node)) {
      if (node.name.text === "__TAURI_INTERNALS__") {
        violations.push(
          `${filePath}:${getLine(sourceFile, node)}: forbidden __TAURI_INTERNALS__ access`,
        );
      }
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
          const chain = formatCallee(node) || `${objKind}.${propName}`;
          violations.push(
            `${filePath}:${getLine(sourceFile, node)}: forbidden network alias/reference escape "${chain}"`,
          );
        }
      }
    }

    // Reject bare identifier alias/reference escape for fetch / axios / XMLHttpRequest
    if (
      ts.isIdentifier(node) &&
      (node.text === "fetch" || node.text === "axios" || node.text === "XMLHttpRequest")
    ) {
      const p = node.parent;
      const isImportDecl =
        ts.isImportSpecifier(p) ||
        ts.isImportClause(p) ||
        ts.isNamespaceImport(p) ||
        ts.isImportEqualsDeclaration(p);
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
        violations.push(
          `${filePath}:${getLine(sourceFile, node)}: forbidden network alias/reference escape "${node.text}"`,
        );
      }
    }

    if (ts.isCallExpression(node)) {
      const calleeExpr = unwrapExpr(node.expression);
      const calleeText = formatCallee(calleeExpr);

      // Dynamic import / require
      if (calleeExpr.kind === ts.SyntaxKind.ImportKeyword || calleeText === "require") {
        const arg0 = node.arguments[0] ? unwrapExpr(node.arguments[0]) : null;
        if (!arg0 || (!ts.isStringLiteral(arg0) && !ts.isNoSubstitutionTemplateLiteral(arg0))) {
          violations.push(
            `${filePath}:${getLine(sourceFile, node)}: dynamic import/require must use a static string literal`,
          );
        } else {
          const spec = arg0.text;
          if (spec === "@tauri-apps/api/core") {
            violations.push(
              `${filePath}:${getLine(sourceFile, node)}: dynamic import/require of @tauri-apps/api/core is forbidden`,
            );
          } else {
            if (FORBIDDEN_IMPORT_RE.test(spec)) {
              violations.push(
                `${filePath}:${getLine(sourceFile, node)}: forbidden dynamic import/require "${spec}"`,
              );
            }
            if (spec === "axios" || spec.startsWith("axios/")) {
              violations.push(
                `${filePath}:${getLine(sourceFile, node)}: forbidden network import "${spec}"`,
              );
            }
            const resolved = resolveTsModule(spec, filePath, rootDir);
            if (resolved && !isTypesPath(resolved, rootDir)) {
              nextFiles.push(resolved);
            }
          }
        }
      }

      // Tracked invoke calls
      const isTrackedInvoke =
        (ts.isIdentifier(calleeExpr) && trackedInvokeNames.has(calleeExpr.text)) ||
        (ts.isPropertyAccessExpression(calleeExpr) &&
          ts.isIdentifier(calleeExpr.expression) &&
          trackedCoreNamespaces.has(calleeExpr.expression.text) &&
          calleeExpr.name.text === "invoke");

      if (isTrackedInvoke) {
        const arg0 = node.arguments[0] ? unwrapExpr(node.arguments[0]) : null;
        if (
          !arg0 ||
          (!ts.isStringLiteral(arg0) && !ts.isNoSubstitutionTemplateLiteral(arg0))
        ) {
          violations.push(
            `${filePath}:${getLine(sourceFile, node)}: invoke() must use a static string literal command`,
          );
        } else if (!ALLOWED_INVOKE_COMMANDS.has(arg0.text)) {
          violations.push(
            `${filePath}:${getLine(sourceFile, node)}: forbidden invoke command "${arg0.text}"`,
          );
        }
      }

      // Network exfiltration primitives
      const isForbiddenNetCall =
        calleeText === "fetch" ||
        calleeText === "axios" ||
        calleeText.startsWith("axios.") ||
        (ts.isPropertyAccessExpression(calleeExpr) &&
          (calleeExpr.name.text === "fetch" ||
            calleeExpr.name.text === "sendBeacon" ||
            classifyGlobalExpr(calleeExpr.expression, aliasKinds) === "axios"));
      if (isForbiddenNetCall) {
        const displayCallee = calleeText || formatCallee(calleeExpr) || "network";
        violations.push(
          `${filePath}:${getLine(sourceFile, node)}: forbidden network call "${displayCallee}()"`,
        );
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
        violations.push(
          `${filePath}:${getLine(sourceFile, node)}: forbidden XMLHttpRequest instantiation`,
        );
      }
    }

    // Forbidden RPA command string literals & __TAURI_INTERNALS__ literals
    if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) {
      if (FORBIDDEN_FRONTEND_CMD_LITERALS.has(node.text)) {
        violations.push(
          `${filePath}:${getLine(sourceFile, node)}: forbidden RPA command literal "${node.text}"`,
        );
      }
      if (node.text === "__TAURI_INTERNALS__") {
        const p = node.parent;
        const isElemAccessArg =
          ts.isElementAccessExpression(p) && unwrapExpr(p.argumentExpression) === node;
        const isBindingProp = ts.isBindingElement(p) && p.propertyName === node;
        if (!isElemAccessArg && !isBindingProp) {
          violations.push(
            `${filePath}:${getLine(sourceFile, node)}: forbidden __TAURI_INTERNALS__ literal`,
          );
        }
      }
    }

    ts.forEachChild(node, visit);
  }

  visit(sourceFile);

  return { violations, nextFiles };
}

export function checkFrontendReadonlyFollowup(
  rootDir = process.cwd(),
  entryRelativePaths = ["src/lib/follow-up.ts", "src/view/job-data/ChatThread.tsx"],
) {
  const visited = new Set();
  const queue = entryRelativePaths.map((p) => resolve(rootDir, p));
  const violations = [];

  while (queue.length > 0) {
    const absPath = queue.shift();
    if (!absPath || visited.has(absPath)) continue;
    visited.add(absPath);

    if (!existsSync(absPath)) {
      violations.push(`Missing frontend entry/import file: ${relative(rootDir, absPath)}`);
      continue;
    }

    const relPath = relative(rootDir, absPath).split("\\").join("/");
    const text = readFileSync(absPath, "utf8");
    const { violations: fileViolations, nextFiles } = scanFrontendModuleSource(
      text,
      relPath,
      rootDir,
    );
    violations.push(...fileViolations);
    for (const next of nextFiles) {
      if (!visited.has(next)) {
        queue.push(next);
      }
    }
  }

  return { visitedFiles: [...visited].map((p) => relative(rootDir, p).split("\\").join("/")), violations };
}

/**
 * Masks Rust comments and string/raw-string/char literals with spaces (preserving newlines
 * and length 1:1) so brace balancing and item signature matching never trip on comment/string `{}`.
 */
export function maskRustCommentsAndStrings(source) {
  const chars = Array.from(source);
  const out = chars.slice();
  const len = chars.length;
  let i = 0;

  while (i < len) {
    const ch = chars[i];
    const next = chars[i + 1];

    // Line comment
    if (ch === "/" && next === "/") {
      while (i < len && chars[i] !== "\n") {
        out[i] = " ";
        i++;
      }
      continue;
    }

    // Nested block comment
    if (ch === "/" && next === "*") {
      out[i] = " ";
      out[i + 1] = " ";
      i += 2;
      let depth = 1;
      while (i < len && depth > 0) {
        if (chars[i] === "/" && chars[i + 1] === "*") {
          out[i] = " ";
          out[i + 1] = " ";
          depth++;
          i += 2;
        } else if (chars[i] === "*" && chars[i + 1] === "/") {
          out[i] = " ";
          out[i + 1] = " ";
          depth--;
          i += 2;
        } else {
          if (chars[i] !== "\n") out[i] = " ";
          i++;
        }
      }
      continue;
    }

    // Raw string literal: r"..." or r#"..."# or br"..." / br#"..."#
    const isByteRaw =
      ch === "b" &&
      next === "r" &&
      (i === 0 || !/[A-Za-z0-9_]/.test(chars[i - 1]));
    const isPlainRaw =
      ch === "r" && (i === 0 || !/[A-Za-z0-9_]/.test(chars[i - 1]));
    if (isByteRaw || isPlainRaw) {
      let j = i + (isByteRaw ? 2 : 1);
      let hashes = 0;
      while (j < len && chars[j] === "#") {
        hashes++;
        j++;
      }
      if (j < len && chars[j] === '"') {
        for (let k = i; k <= j; k++) out[k] = " ";
        i = j + 1;
        while (i < len) {
          if (chars[i] === '"') {
            let matched = true;
            for (let h = 1; h <= hashes; h++) {
              if (chars[i + h] !== "#") {
                matched = false;
                break;
              }
            }
            if (matched) {
              for (let k = 0; k <= hashes; k++) {
                out[i + k] = " ";
              }
              i += hashes + 1;
              break;
            }
          }
          if (chars[i] !== "\n") out[i] = " ";
          i++;
        }
        continue;
      }
    }

    // Normal or byte string literal: "..." or b"..."
    if (
      ch === '"' ||
      (ch === "b" && next === '"' && (i === 0 || !/[A-Za-z0-9_]/.test(chars[i - 1])))
    ) {
      if (ch === "b") {
        out[i] = " ";
        i++;
      }
      out[i] = " ";
      i++;
      while (i < len) {
        if (chars[i] === "\\" && i + 1 < len) {
          if (chars[i] !== "\n") out[i] = " ";
          if (chars[i + 1] !== "\n") out[i + 1] = " ";
          i += 2;
          continue;
        }
        if (chars[i] === '"') {
          out[i] = " ";
          i++;
          break;
        }
        if (chars[i] !== "\n") out[i] = " ";
        i++;
      }
      continue;
    }

    // Char literal (avoid lifetimes like 'a or 'static)
    if (ch === "'") {
      if (chars[i + 1] === "\\" && i + 3 < len && chars[i + 3] === "'") {
        for (let k = 0; k < 4; k++) {
          if (chars[i + k] !== "\n") out[i + k] = " ";
        }
        i += 4;
        continue;
      }
      if (i + 2 < len && chars[i + 1] !== "'" && chars[i + 2] === "'") {
        for (let k = 0; k < 3; k++) {
          if (chars[i + k] !== "\n") out[i + k] = " ";
        }
        i += 3;
        continue;
      }
    }

    i++;
  }

  return out.join("");
}

/**
 * Strips Rust comments (// and nested /* ... *\/) while preserving string/raw-string literals.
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

    // Raw string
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

    // Standard string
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

    out += ch;
    i++;
  }

  return out;
}

export function extractAllRustItems(source, startRegex, mode = "block") {
  const masked = maskRustCommentsAndStrings(source);
  const flags = startRegex.flags.includes("g") ? startRegex.flags : `${startRegex.flags}g`;
  const re = new RegExp(startRegex.source, flags);
  const items = [];
  let match;

  while ((match = re.exec(masked)) !== null) {
    const startIdx = match.index;
    if (mode === "semicolon") {
      let depth = 0;
      let endIdx = -1;
      for (let i = startIdx; i < masked.length; i++) {
        if (masked[i] === "{") depth++;
        else if (masked[i] === "}") depth--;
        else if (masked[i] === ";" && depth === 0) {
          endIdx = i;
          break;
        }
      }
      if (endIdx < 0) break;
      items.push(source.slice(startIdx, endIdx + 1));
      re.lastIndex = endIdx + 1;
      continue;
    }

    let braceStart = -1;
    for (let i = startIdx; i < masked.length; i++) {
      if (masked[i] === "{") {
        braceStart = i;
        break;
      }
    }
    if (braceStart < 0) break;

    let depth = 0;
    let endIdx = -1;
    for (let i = braceStart; i < masked.length; i++) {
      if (masked[i] === "{") depth++;
      else if (masked[i] === "}") {
        depth--;
        if (depth === 0) {
          endIdx = i;
          break;
        }
      }
    }
    if (endIdx < 0) break;
    items.push(source.slice(startIdx, endIdx + 1));
    re.lastIndex = endIdx + 1;
  }

  return items;
}

export function extractRustItem(source, startRegex, mode = "block") {
  return extractAllRustItems(source, startRegex, mode)[0] ?? null;
}

function checkRustBlockSymbols(blockText, label, violations) {
  const uncommented = stripRustComments(blockText);
  for (const [sym, pattern] of BACKEND_FORBIDDEN_SYMBOLS) {
    if (pattern.test(uncommented)) {
      violations.push(`${label}: forbidden RPA/send/browser symbol "${sym}"`);
    }
  }
  return uncommented;
}

export function checkBackendSources({
  jobRs,
  tasksRs,
  baseRs,
  runRs,
  promptsModRs,
  followupDraftMd,
}) {
  const violations = [];

  // 1. command/job.rs follow-up + URL items
  const jobItemSpecs = [
    ["followup_style_instruction", /\bfn\s+followup_style_instruction\b/, "block"],
    ["render_followup_fallback", /\bfn\s+render_followup_fallback\b/, "block"],
    ["finalize_followup_result", /\bfn\s+finalize_followup_result\b/, "block"],
    ["draft_followup_with_config", /\basync\s+fn\s+draft_followup_with_config\b/, "block"],
    ["draft_followup_result", /\basync\s+fn\s+draft_followup_result\b/, "block"],
    ["draft_followup_message", /\basync\s+fn\s+draft_followup_message\b/, "block"],
    ["validate_job_source_url", /\bfn\s+validate_job_source_url\b/, "block"],
    ["job_open_source", /\bfn\s+job_open_source\b/, "block"],
  ];

  const jobBlocks = {};
  for (const [name, re, mode] of jobItemSpecs) {
    const block = extractRustItem(jobRs, re, mode);
    if (!block) {
      violations.push(`src-tauri/src/command/job.rs: missing item "${name}"`);
      continue;
    }
    jobBlocks[name] = checkRustBlockSymbols(block, `command/job.rs::${name}`, violations);
  }

  if (jobBlocks.draft_followup_message && !/\bdraft_followup_result\s*\(/.test(jobBlocks.draft_followup_message)) {
    violations.push("command/job.rs::draft_followup_message must delegate to draft_followup_result()");
  }
  if (jobBlocks.draft_followup_result && !/\bdraft_followup_with_config\s*\(/.test(jobBlocks.draft_followup_result)) {
    violations.push("command/job.rs::draft_followup_result must call draft_followup_with_config()");
  }
  if (jobBlocks.job_open_source) {
    if (!/\bvalidate_job_source_url\s*\(/.test(jobBlocks.job_open_source)) {
      violations.push("command/job.rs::job_open_source must call validate_job_source_url()");
    }
    if (!/OpenerExt::opener\b/.test(jobBlocks.job_open_source)) {
      violations.push("command/job.rs::job_open_source must open via OpenerExt::opener");
    }
  }
  if (jobBlocks.validate_job_source_url) {
    const v = jobBlocks.validate_job_source_url;
    if (!/\bvalidate_external_url\s*\(/.test(v)) {
      violations.push("command/job.rs::validate_job_source_url must call validate_external_url()");
    }
    for (const domain of ["zhipin.com", "liepin.com", "51job.com"]) {
      if (!v.includes(`"${domain}"`)) {
        violations.push(`command/job.rs::validate_job_source_url missing allowlist domain "${domain}"`);
      }
    }
    if (!/host\s*==\s*\*domain\s*\|\|\s*host\.ends_with\s*\(/.test(v)) {
      violations.push("command/job.rs::validate_job_source_url missing subdomain boundary check");
    }
  }

  // 2. agent/tasks.rs + agent/prompts/followup_draft.md: FollowupDraftTask + prompt anti-injection guard
  const structBlock = extractRustItem(tasksRs, /\bstruct\s+FollowupDraftTask\b/, "block");
  const implBlocks = extractAllRustItems(
    tasksRs,
    /(?:^|[;\n}])\s*(?:unsafe\s+)?impl\b[^{;]*?\bFollowupDraftTask\b/g,
    "block",
  );

  if (promptsModRs !== undefined) {
    const promptConstBlock = extractRustItem(
      promptsModRs,
      /\bpub\s+const\s+FOLLOWUP_DRAFT\s*:/,
      "semicolon",
    );
    if (!promptConstBlock) {
      violations.push("src-tauri/src/agent/prompts/mod.rs: missing FOLLOWUP_DRAFT");
    } else if (!/include_str!\s*\(\s*"followup_draft\.md"\s*\)/.test(stripRustComments(promptConstBlock))) {
      violations.push("agent/prompts/mod.rs::FOLLOWUP_DRAFT must include_str!(\"followup_draft.md\")");
    }
  }
  if (followupDraftMd !== undefined) {
    if (!followupDraftMd.trim()) {
      violations.push("src-tauri/src/agent/prompts/followup_draft.md: prompt is empty");
    } else if (!followupDraftMd.includes("{{__NO_INJECTION__}}")) {
      violations.push("agent/prompts/followup_draft.md must retain {{__NO_INJECTION__}}");
    }
  }
  if (!structBlock) {
    violations.push("src-tauri/src/agent/tasks.rs: missing FollowupDraftTask");
  } else {
    checkRustBlockSymbols(structBlock, "agent/tasks.rs::FollowupDraftTask", violations);
  }
  const hasAgentTaskImpl = implBlocks.some((block) =>
    /\bimpl\b[^{;]*\bAgentTask\s+for\s+FollowupDraftTask\b/.test(maskRustCommentsAndStrings(block)),
  );
  if (!hasAgentTaskImpl) {
    violations.push("src-tauri/src/agent/tasks.rs: missing impl AgentTask for FollowupDraftTask");
  }
  implBlocks.forEach((block, idx) => {
    const isAgentTaskImpl = /\bimpl\b[^{;]*\bAgentTask\s+for\s+FollowupDraftTask\b/.test(
      maskRustCommentsAndStrings(block),
    );
    const label = isAgentTaskImpl
      ? "agent/tasks.rs::impl AgentTask for FollowupDraftTask"
      : `agent/tasks.rs::impl FollowupDraftTask#${idx + 1}`;
    const clean = checkRustBlockSymbols(block, label, violations);
    if (isAgentTaskImpl && !/\bprompts::with_shared\s*\(\s*prompts::FOLLOWUP_DRAFT\s*\)/.test(clean)) {
      violations.push("agent/tasks.rs::FollowupDraftTask must wrap prompts::FOLLOWUP_DRAFT with prompts::with_shared()");
    }
  });

  // 3. command/base.rs::validate_external_url
  const baseUrlFn = extractRustItem(baseRs, /\bfn\s+validate_external_url\b/, "block");
  if (!baseUrlFn) {
    violations.push("src-tauri/src/command/base.rs: missing validate_external_url");
  } else {
    const clean = checkRustBlockSymbols(baseUrlFn, "command/base.rs::validate_external_url", violations);
    if (!clean.includes('"http"') || !clean.includes('"https"')) {
      violations.push("command/base.rs::validate_external_url must enforce http/https schemes");
    }
  }

  // 4. agent/run.rs non-test code
  const runMasked = maskRustCommentsAndStrings(runRs);
  const cfgTestIdx = runMasked.search(/#\[\s*cfg\s*\(\s*test\s*\)\s*\]/);
  const runNonTest = cfgTestIdx >= 0 ? runRs.slice(0, cfgTestIdx) : runRs;
  const runClean = stripRustComments(runNonTest);
  if (/\bcrate::rpa\b/.test(runClean) || /\bcrate::browser\b/.test(runClean)) {
    violations.push("agent/run.rs non-test code must not reference crate::rpa or crate::browser");
  }

  return { violations };
}

export function checkBackendReadonlyFollowup(rootDir = process.cwd()) {
  const jobRs = readFileSync(resolve(rootDir, "src-tauri/src/command/job.rs"), "utf8");
  const tasksRs = readFileSync(resolve(rootDir, "src-tauri/src/agent/tasks.rs"), "utf8");
  const baseRs = readFileSync(resolve(rootDir, "src-tauri/src/command/base.rs"), "utf8");
  const runRs = readFileSync(resolve(rootDir, "src-tauri/src/agent/run.rs"), "utf8");
  const promptsModRs = readFileSync(resolve(rootDir, "src-tauri/src/agent/prompts/mod.rs"), "utf8");
  const followupDraftMd = readFileSync(
    resolve(rootDir, "src-tauri/src/agent/prompts/followup_draft.md"),
    "utf8",
  );
  return checkBackendSources({ jobRs, tasksRs, baseRs, runRs, promptsModRs, followupDraftMd });
}

export function runReadonlyFollowupCheck(rootDir = process.cwd()) {
  const fe = checkFrontendReadonlyFollowup(rootDir);
  const be = checkBackendReadonlyFollowup(rootDir);
  const violations = [...fe.violations, ...be.violations];
  return {
    ok: violations.length === 0,
    visitedFrontendFiles: fe.visitedFiles,
    violations,
  };
}

async function main() {
  const rootDir = process.argv[2] ? resolve(process.argv[2]) : process.cwd();
  const result = runReadonlyFollowupCheck(rootDir);
  if (!result.ok) {
    console.error(`Read-only follow-up guard failed (${result.violations.length} violations):`);
    for (const v of result.violations) {
      console.error(`- ${v}`);
    }
    process.exit(1);
  }
  console.log(
    `Read-only follow-up guard OK (${result.visitedFrontendFiles.length} frontend modules + backend AST verified).`,
  );
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await main();
}
