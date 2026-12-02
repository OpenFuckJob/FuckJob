import { readFile, readdir } from "node:fs/promises";
import { extname, join, relative, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import ts from "typescript";

export const RULE1_RE = /[（(][^）)\r\n]{1,60}[）)]/;
export const RULE2_METRIC_RE = /[0-9¥$%·/]|(?:\b(?:ms|kb|mb|gb|s|h|d|k)\b)/i;
export const RULE2_PROSE_RE = /^(?:开启后|关闭后|用于|设置|允许|开启将|自动为)/;
export const RULE3_RE =
  /0600\s*权限|LaunchAgent|SHA-?256\s*校验|标准输入传递|零内核扩展|本地离线绝不上传|绝不上传|军工级|零信任/i;
export const RULE5_COUNT_RE =
  /[（(]\s*(?:(?:\d+|X)(?:\s*\/\s*[天条个次场%])?|不限日额)\s*[）)]/;
export const RULE5_ZH_PAREN_RE = /[\u4e00-\u9fa5]\s*[（(][^）)]{1,20}[）)]/;

const ALLOW_PRAGMA_RE = /clean-ui-copy-allow/g;

const EXCLUDED_SETTING_SUBTITLE_CONTAINERS = new Set([
  "Empty",
  "Alert",
  "Modal",
  "Popconfirm",
  "List.Item.Meta",
  "Radio",
  "Tooltip",
]);

const SETTING_CONTROL_TAGS = new Set([
  "Switch",
  "Segmented",
  "Input",
  "Input.TextArea",
  "Input.Password",
  "Input.Search",
  "InputNumber",
  "Select",
  "AutoComplete",
  "Slider",
  "Checkbox",
  "Radio",
  "Button",
]);

const SETTING_FIELD_COMPONENTS = new Set([
  "SettingToggle",
  "SettingSlider",
  "SettingHeading",
]);

const STRUCTURAL_TITLE_COMPONENTS = new Set([
  "Card",
  "Modal",
  "Drawer",
  "Alert",
  "Descriptions",
  "Descriptions.Item",
  "Form.Item",
  "Popconfirm",
  "SettingToggle",
  "SettingSlider",
  "SettingHeading",
  "SettingGroup",
  "Steps",
  "Collapse",
]);

const TOOLTIP_ONLY_TITLE_TAGS = new Set([
  "div",
  "span",
  "p",
  "li",
  "ul",
  "button",
  "a",
  "label",
  "img",
  "svg",
  "Button",
  "Input",
  "Input.TextArea",
  "Input.Password",
  "Input.Search",
  "InputNumber",
  "Select",
  "AutoComplete",
  "Switch",
  "Tag",
  "Checkbox",
  "Radio",
  "Tooltip",
  "Badge",
]);

const VISIBLE_COPY_PROPS = new Set([
  "label",
  "header",
  "tab",
  "message",
  "okText",
  "cancelText",
  "emptyText",
  "tagline",
  "summary",
  "badge",
  "description",
  "subtitle",
]);

const EXEMPT_ATTRS = new Set([
  "alt",
  "className",
  "class",
  "style",
  "styles",
  "key",
  "id",
  "name",
  "value",
  "defaultValue",
  "type",
  "icon",
  "href",
  "src",
  "target",
  "rel",
  "role",
  "color",
  "size",
  "validateStatus",
  "pattern",
  "accept",
]);

const INLINE_JSX_TAGS = new Set([
  "span",
  "strong",
  "em",
  "b",
  "i",
  "small",
  "a",
  "Button",
  "Tag",
  "Tooltip",
  "Badge",
]);

const SKIP_CHILDREN_TAGS = new Set(["style", "script", "code", "kbd"]);

const UI_OBJECT_PROP_NAMES = new Set([
  "title",
  "label",
  "header",
  "tab",
  "tagline",
  "summary",
  "badge",
  "description",
  "subtitle",
  "okText",
  "cancelText",
  "emptyText",
]);

const MODAL_METHODS = new Set(["confirm", "info", "success", "warning", "error"]);
const MESSAGE_METHODS = new Set(["info", "success", "warning", "error", "loading", "open"]);

function unwrapExpression(node) {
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

function formatPropertyAccess(node) {
  if (ts.isIdentifier(node)) return node.text;
  if (ts.isPropertyAccessExpression(node)) {
    const left = formatPropertyAccess(node.expression);
    return left ? `${left}.${node.name.text}` : node.name.text;
  }
  return "";
}

function getJsxTagName(tagNameNode) {
  if (!tagNameNode) return "";
  if (ts.isIdentifier(tagNameNode)) return tagNameNode.text;
  if (ts.isPropertyAccessExpression(tagNameNode)) {
    return formatPropertyAccess(tagNameNode);
  }
  return "";
}

function isIconTag(tagName) {
  return /(?:Outlined|Filled|TwoTone)$/.test(tagName) || /^Icon[A-Z]/.test(tagName);
}

function isInsideSkippedContainer(node) {
  let cur = node.parent;
  while (cur) {
    if (ts.isJsxElement(cur)) {
      const tag = getJsxTagName(cur.openingElement.tagName);
      if (SKIP_CHILDREN_TAGS.has(tag)) return true;
    }
    cur = cur.parent;
  }
  return false;
}

function isInsideConditionalBranch(node) {
  let cur = node;
  while (cur && cur.parent) {
    const p = cur.parent;
    if (ts.isConditionalExpression(p) && (p.whenTrue === cur || p.whenFalse === cur)) {
      return true;
    }
    if (
      ts.isBinaryExpression(p) &&
      (p.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken ||
        p.operatorToken.kind === ts.SyntaxKind.BarBarToken ||
        p.operatorToken.kind === ts.SyntaxKind.QuestionQuestionToken)
    ) {
      return true;
    }
    if (ts.isFunctionLike(p) || ts.isSourceFile(p)) break;
    cur = p;
  }
  return false;
}

function isInsideExcludedSubtitleAncestor(jsxEl) {
  let cur = jsxEl.parent;
  while (cur) {
    if (ts.isJsxElement(cur)) {
      const tag = getJsxTagName(cur.openingElement.tagName);
      if (EXCLUDED_SETTING_SUBTITLE_CONTAINERS.has(tag)) return true;
    }
    if (ts.isJsxAttribute(cur)) {
      // e.g. <Empty description={<Text type="secondary">...</Text>} />
      const jsxOwner = cur.parent?.parent;
      if (jsxOwner && (ts.isJsxOpeningElement(jsxOwner) || ts.isJsxSelfClosingElement(jsxOwner))) {
        const tag = getJsxTagName(jsxOwner.tagName);
        if (EXCLUDED_SETTING_SUBTITLE_CONTAINERS.has(tag)) return true;
      }
    }
    if (ts.isCallExpression(cur)) {
      const callee = formatPropertyAccess(cur.expression);
      if (/^(?:Modal|modal)\.(?:confirm|info|success|warning|error)$/.test(callee)) {
        return true;
      }
    }
    if (ts.isFunctionLike(cur) || ts.isSourceFile(cur)) break;
    cur = cur.parent;
  }
  return false;
}

const MAX_COMBINATIONS = 16;

function resolveLocalConstInitializer(identNode, sourceFile) {
  if (!sourceFile || !ts.isIdentifier(identNode)) return null;
  const targetName = identNode.text;
  const identPos = identNode.getStart(sourceFile);

  const patternBindsName = (nameNode) => {
    if (!nameNode) return false;
    if (ts.isIdentifier(nameNode)) return nameNode.text === targetName;
    if (ts.isObjectBindingPattern(nameNode)) {
      return nameNode.elements.some((el) => patternBindsName(el.name));
    }
    if (ts.isArrayBindingPattern(nameNode)) {
      return nameNode.elements.some((el) => ts.isBindingElement(el) && patternBindsName(el.name));
    }
    return false;
  };

  let cur = identNode.parent;
  while (cur) {
    if (ts.isBlock(cur) || ts.isSourceFile(cur) || ts.isCaseClause(cur) || ts.isDefaultClause(cur)) {
      const stmts = cur.statements || [];
      let foundNonConst = false;
      for (let i = stmts.length - 1; i >= 0; i--) {
        const stmt = stmts[i];
        if (!ts.isSourceFile(cur) && stmt.getStart(sourceFile) >= identPos) continue;
        if (ts.isVariableStatement(stmt)) {
          const isConst = (stmt.declarationList.flags & ts.NodeFlags.Const) !== 0;
          for (const decl of stmt.declarationList.declarations) {
            if (ts.isIdentifier(decl.name) && decl.name.text === targetName) {
              if (isConst && decl.initializer) return decl.initializer;
              foundNonConst = true;
            } else if (patternBindsName(decl.name)) {
              foundNonConst = true;
            }
          }
        } else if (ts.isFunctionDeclaration(stmt) && stmt.name?.text === targetName) {
          foundNonConst = true;
        }
      }
      if (foundNonConst) return null;
    }
    if (ts.isFunctionLike(cur) && cur.parameters) {
      if (cur.parameters.some((param) => patternBindsName(param.name))) {
        return null;
      }
    }
    cur = cur.parent;
  }
  return null;
}

function collectTypographyBindings(sourceFile) {
  const typographyNamespaces = new Set(["Typography"]);
  const antdNamespaces = new Set();
  const textTags = new Set(["Typography.Text"]);
  const titleTags = new Set(["Typography.Title"]);
  const paragraphTags = new Set(["Typography.Paragraph"]);

  const addTypographyNs = (ns) => {
    typographyNamespaces.add(ns);
    textTags.add(`${ns}.Text`);
    titleTags.add(`${ns}.Title`);
    paragraphTags.add(`${ns}.Paragraph`);
  };

  const addAntdNs = (ns) => {
    antdNamespaces.add(ns);
    textTags.add(`${ns}.Typography.Text`);
    titleTags.add(`${ns}.Typography.Title`);
    paragraphTags.add(`${ns}.Typography.Paragraph`);
  };

  for (const stmt of sourceFile.statements) {
    if (ts.isImportDeclaration(stmt) && ts.isStringLiteral(stmt.moduleSpecifier)) {
      if (stmt.moduleSpecifier.text === "antd" && stmt.importClause) {
        if (stmt.importClause.namedBindings) {
          if (ts.isNamedImports(stmt.importClause.namedBindings)) {
            for (const el of stmt.importClause.namedBindings.elements) {
              const imported = el.propertyName?.text ?? el.name.text;
              if (imported === "Typography") {
                addTypographyNs(el.name.text);
              }
            }
          } else if (ts.isNamespaceImport(stmt.importClause.namedBindings)) {
            addAntdNs(stmt.importClause.namedBindings.name.text);
          }
        }
      }
    }
  }

  function visitBindings(node) {
    if (ts.isVariableDeclaration(node) && node.initializer) {
      const initName = formatPropertyAccess(unwrapExpression(node.initializer));
      const isTypographySource =
        typographyNamespaces.has(initName) ||
        [...antdNamespaces].some((ns) => initName === `${ns}.Typography`);
      const isAntdSource = antdNamespaces.has(initName);

      if (ts.isObjectBindingPattern(node.name)) {
        if (isTypographySource) {
          for (const el of node.name.elements) {
            if (ts.isBindingElement(el) && ts.isIdentifier(el.name)) {
              const propName =
                el.propertyName && ts.isIdentifier(el.propertyName)
                  ? el.propertyName.text
                  : el.name.text;
              const localName = el.name.text;
              if (propName === "Text") textTags.add(localName);
              if (propName === "Title") titleTags.add(localName);
              if (propName === "Paragraph") paragraphTags.add(localName);
            }
          }
        } else if (isAntdSource) {
          for (const el of node.name.elements) {
            if (ts.isBindingElement(el) && ts.isIdentifier(el.name)) {
              const propName =
                el.propertyName && ts.isIdentifier(el.propertyName)
                  ? el.propertyName.text
                  : el.name.text;
              if (propName === "Typography") {
                addTypographyNs(el.name.text);
              }
            }
          }
        }
      } else if (ts.isIdentifier(node.name)) {
        const localName = node.name.text;
        if (isTypographySource) {
          addTypographyNs(localName);
        } else if (isAntdSource) {
          addAntdNs(localName);
        } else if (textTags.has(initName)) {
          textTags.add(localName);
        } else if (titleTags.has(initName)) {
          titleTags.add(localName);
        } else if (paragraphTags.has(initName)) {
          paragraphTags.add(localName);
        }
      }
    }
    ts.forEachChild(node, visitBindings);
  }
  visitBindings(sourceFile);

  return { textTags, titleTags, paragraphTags };
}

function getJsxAttribute(openingEl, attrName) {
  for (const prop of openingEl.attributes.properties) {
    if (ts.isJsxAttribute(prop) && prop.name.text === attrName) {
      return prop;
    }
  }
  return null;
}

function isSecondaryTypographyText(jsxEl, bindings) {
  const opening = ts.isJsxElement(jsxEl) ? jsxEl.openingElement : jsxEl;
  const tagName = getJsxTagName(opening.tagName);
  if (!bindings.textTags.has(tagName)) return false;
  const typeAttr = getJsxAttribute(opening, "type");
  if (!typeAttr || !typeAttr.initializer) return false;
  if (ts.isStringLiteral(typeAttr.initializer)) {
    return typeAttr.initializer.text === "secondary";
  }
  if (ts.isJsxExpression(typeAttr.initializer) && typeAttr.initializer.expression) {
    const expr = unwrapExpression(typeAttr.initializer.expression);
    return ts.isStringLiteral(expr) && expr.text === "secondary";
  }
  return false;
}

function containsSettingControl(node) {
  if (!node) return false;
  if (ts.isJsxElement(node)) {
    const tag = getJsxTagName(node.openingElement.tagName);
    if (SETTING_CONTROL_TAGS.has(tag)) return true;
    // Allow shallow wrapper (div, Space, span) when checking sibling control pairing
    if (tag === "div" || tag === "Space" || tag === "span") {
      return node.children.some((c) => containsSettingControl(c));
    }
    return false;
  }
  if (ts.isJsxSelfClosingElement(node)) {
    const tag = getJsxTagName(node.tagName);
    return SETTING_CONTROL_TAGS.has(tag);
  }
  if (ts.isJsxFragment(node)) {
    return node.children.some((c) => containsSettingControl(c));
  }
  return false;
}

function hasSiblingSettingControl(jsxEl) {
  const parent = jsxEl.parent;
  if (!parent) return false;
  if (ts.isJsxElement(parent) || ts.isJsxFragment(parent)) {
    return parent.children.some((child) => child !== jsxEl && containsSettingControl(child));
  }
  return false;
}

/**
 * Reconstructs string/template/conditional/JSX expressions into copy entries:
 * Array<{ text: string, hasDynamicExpr: boolean, isConditional: boolean, node: ts.Node }>
 */
function extractCopyValues(
  expr,
  bindings,
  inConditional = false,
  sourceFile = null,
  visitedIds = new Set(),
) {
  const node = unwrapExpression(expr);
  if (!node) return [];

  if (ts.isStringLiteral(node) || ts.isNoSubstitutionTemplateLiteral(node)) {
    return [{ text: node.text, hasDynamicExpr: false, isConditional: inConditional, node }];
  }

  if (ts.isIdentifier(node) && sourceFile && !visitedIds.has(node.text)) {
    const init = resolveLocalConstInitializer(node, sourceFile);
    if (init) {
      const nextVisited = new Set(visitedIds);
      nextVisited.add(node.text);
      return extractCopyValues(init, bindings, inConditional, sourceFile, nextVisited).map(
        (entry) => ({ ...entry, node }),
      );
    }
  }

  if (ts.isTemplateExpression(node)) {
    let placeholderText = node.head.text;
    let candidates = [
      { text: node.head.text, hasDynamicExpr: false, isConditional: inConditional, node },
    ];
    for (const span of node.templateSpans) {
      placeholderText += "X" + span.literal.text;
      const spanVals = extractCopyValues(
        span.expression,
        bindings,
        inConditional,
        sourceFile,
        visitedIds,
      );
      const branches =
        spanVals.length > 0
          ? spanVals
          : [{ text: "X", hasDynamicExpr: true, isConditional: inConditional, node: span.expression }];
      const next = [];
      for (const base of candidates) {
        for (const br of branches) {
          if (next.length >= MAX_COMBINATIONS) break;
          next.push({
            text: `${base.text}${br.text}${span.literal.text}`,
            hasDynamicExpr: Boolean(base.hasDynamicExpr || br.hasDynamicExpr),
            isConditional: Boolean(inConditional || base.isConditional || br.isConditional),
            node,
          });
        }
        if (next.length >= MAX_COMBINATIONS) break;
      }
      if (next.length > 0) {
        candidates = next;
      }
    }
    if (!candidates.some((c) => c.text === placeholderText) && candidates.length < MAX_COMBINATIONS) {
      candidates.push({
        text: placeholderText,
        hasDynamicExpr: true,
        isConditional: inConditional,
        node,
      });
    }
    return candidates;
  }

  if (ts.isConditionalExpression(node)) {
    return [
      ...extractCopyValues(node.whenTrue, bindings, true, sourceFile, visitedIds),
      ...extractCopyValues(node.whenFalse, bindings, true, sourceFile, visitedIds),
    ];
  }

  if (ts.isBinaryExpression(node)) {
    const op = node.operatorToken.kind;
    if (op === ts.SyntaxKind.AmpersandAmpersandToken) {
      return extractCopyValues(node.right, bindings, true, sourceFile, visitedIds);
    }
    if (
      op === ts.SyntaxKind.BarBarToken ||
      op === ts.SyntaxKind.QuestionQuestionToken
    ) {
      return [
        ...extractCopyValues(node.left, bindings, true, sourceFile, visitedIds),
        ...extractCopyValues(node.right, bindings, true, sourceFile, visitedIds),
      ];
    }
    if (op === ts.SyntaxKind.PlusToken) {
      const leftVals = extractCopyValues(node.left, bindings, inConditional, sourceFile, visitedIds);
      const rightVals = extractCopyValues(node.right, bindings, inConditional, sourceFile, visitedIds);
      const leftCandidates =
        leftVals.length > 0
          ? leftVals
          : [{ text: "X", hasDynamicExpr: true, isConditional: inConditional, node: node.left }];
      const rightCandidates =
        rightVals.length > 0
          ? rightVals
          : [{ text: "X", hasDynamicExpr: true, isConditional: inConditional, node: node.right }];

      const combined = [];
      for (const l of leftCandidates) {
        for (const r of rightCandidates) {
          if (combined.length >= MAX_COMBINATIONS) break;
          combined.push({
            text: `${l.text}${r.text}`,
            hasDynamicExpr: Boolean(l.hasDynamicExpr || r.hasDynamicExpr),
            isConditional: Boolean(inConditional || l.isConditional || r.isConditional),
            node,
          });
        }
        if (combined.length >= MAX_COMBINATIONS) break;
      }
      return combined;
    }
  }

  if (ts.isJsxElement(node) || ts.isJsxFragment(node)) {
    return extractJsxChildrenCopy(node, bindings, inConditional, sourceFile, visitedIds);
  }

  return [];
}

function isInlineJsxElement(jsxNode, bindings) {
  const tag = ts.isJsxElement(jsxNode)
    ? getJsxTagName(jsxNode.openingElement.tagName)
    : getJsxTagName(jsxNode.tagName);
  return (
    INLINE_JSX_TAGS.has(tag) ||
    bindings.textTags.has(tag) ||
    bindings.titleTags.has(tag) ||
    isIconTag(tag)
  );
}

function extractJsxChildrenCopy(
  jsxContainer,
  bindings,
  inConditional = false,
  sourceFile = null,
  visitedIds = new Set(),
) {
  const results = [];
  let buffers = [
    { text: "", hasDynamicExpr: false, isConditional: inConditional, firstNode: null },
  ];

  const resetBuffers = () => {
    buffers = [
      { text: "", hasDynamicExpr: false, isConditional: inConditional, firstNode: null },
    ];
  };

  const appendText = (str, node, markDynamic = false) => {
    for (const b of buffers) {
      if (!b.firstNode) b.firstNode = node;
      b.text += str;
      if (markDynamic) b.hasDynamicExpr = true;
    }
  };

  const appendBranches = (branches, node) => {
    if (branches.length === 0) {
      appendText("X", node, true);
      return;
    }
    const nextBuffers = [];
    for (const b of buffers) {
      for (const br of branches) {
        if (nextBuffers.length >= MAX_COMBINATIONS) break;
        nextBuffers.push({
          text: b.text + br.text,
          hasDynamicExpr: Boolean(b.hasDynamicExpr || br.hasDynamicExpr),
          isConditional: Boolean(b.isConditional || br.isConditional),
          firstNode: b.firstNode ?? node,
        });
      }
      if (nextBuffers.length >= MAX_COMBINATIONS) break;
    }
    if (nextBuffers.length > 0) {
      buffers = nextBuffers;
    }
  };

  const flush = () => {
    for (const b of buffers) {
      const trimmed = b.text.trim();
      if (trimmed && b.firstNode) {
        results.push({
          text: trimmed,
          hasDynamicExpr: b.hasDynamicExpr,
          isConditional: b.isConditional,
          node: b.firstNode,
        });
      }
    }
    resetBuffers();
  };

  for (const child of jsxContainer.children) {
    if (ts.isJsxText(child)) {
      const raw = child.getText();
      if (/^\s*[\r\n]+\s*$/.test(raw)) {
        continue;
      }
      const normalized = raw.replace(/\s+/g, " ");
      const hasAnyBufferText = buffers.some((b) => b.text.length > 0);
      if (!normalized.trim() && !hasAnyBufferText) continue;
      for (const b of buffers) {
        if (!b.firstNode) b.firstNode = child;
        b.text += b.text ? normalized : normalized.trimStart();
      }
    } else if (ts.isJsxExpression(child)) {
      if (!child.expression) continue;
      const expr = unwrapExpression(child.expression);
      if (ts.isStringLiteral(expr) || ts.isNoSubstitutionTemplateLiteral(expr)) {
        appendText(expr.text, child, false);
      } else if (ts.isTemplateExpression(expr)) {
        const vals = extractCopyValues(expr, bindings, inConditional, sourceFile, visitedIds);
        if (vals.length > 0) {
          appendBranches(vals, child);
        } else {
          appendText("X", child, true);
        }
      } else if (
        ts.isConditionalExpression(expr) ||
        (ts.isBinaryExpression(expr) &&
          (expr.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken ||
            expr.operatorToken.kind === ts.SyntaxKind.BarBarToken ||
            expr.operatorToken.kind === ts.SyntaxKind.QuestionQuestionToken ||
            expr.operatorToken.kind === ts.SyntaxKind.PlusToken))
      ) {
        const isCond = expr.operatorToken?.kind !== ts.SyntaxKind.PlusToken;
        const branches = extractCopyValues(
          expr,
          bindings,
          inConditional || isCond,
          sourceFile,
          visitedIds,
        );
        results.push(...branches);
        appendBranches(branches, child);
      } else if (ts.isIdentifier(expr)) {
        const vals = extractCopyValues(expr, bindings, inConditional, sourceFile, visitedIds);
        if (vals.length > 0) {
          appendBranches(vals, child);
        } else {
          appendText("X", child, true);
        }
      } else {
        appendText("X", child, true);
      }
    } else if (ts.isJsxElement(child) || ts.isJsxSelfClosingElement(child) || ts.isJsxFragment(child)) {
      if (ts.isJsxFragment(child) || isInlineJsxElement(child, bindings)) {
        // Icon self-closing or inline nested element: mark boundary / dynamic placeholder if it has text
        const nestedTag = ts.isJsxElement(child)
          ? getJsxTagName(child.openingElement.tagName)
          : ts.isJsxSelfClosingElement(child)
            ? getJsxTagName(child.tagName)
            : "";
        if (isIconTag(nestedTag)) {
          // Icons inside Typography.Text (e.g. <SafetyCertificateOutlined /> 凭据状态) shouldn't inject "X"
          continue;
        }
        appendText("X", child, true);
      } else {
        flush();
      }
    }
  }
  flush();
  return results;
}

function extractPragmaLines(sourceText) {
  const lines = sourceText.split(/\r?\n/);
  const pragmaLines = new Set();
  let allowPragmaCount = 0;
  for (let idx = 0; idx < lines.length; idx++) {
    const matches = lines[idx].match(ALLOW_PRAGMA_RE);
    if (matches) {
      allowPragmaCount += matches.length;
      pragmaLines.add(idx + 1);
    }
  }
  return { pragmaLines, allowPragmaCount };
}

function getLineCol(sourceFile, node) {
  const pos = node.getStart(sourceFile);
  const { line, character } = sourceFile.getLineAndCharacterOfPosition(pos);
  return { line: line + 1, column: character + 1 };
}

function isSuppressedAtLine(line, pragmaLines) {
  return pragmaLines.has(line) || pragmaLines.has(line - 1);
}

function evaluateTextAgainstRules(entry, ruleSet, sourceFile, filePath, pragmaLines) {
  const text = entry.text.trim();
  if (!text) return [];
  const { line, column } = getLineCol(sourceFile, entry.node);
  const suppressed = isSuppressedAtLine(line, pragmaLines);
  const findings = [];

  const pushFinding = (rule, message, suppressible) => {
    findings.push({
      file: filePath,
      line,
      column,
      rule,
      text,
      message,
      suppressed: suppressible && suppressed,
    });
  };

  if (ruleSet.has(3) && RULE3_RE.test(text)) {
    pushFinding("rule3", "禁止把实现细节或宣传口号放进界面文案（不可豁免）", false);
  }
  if (ruleSet.has(5) && (RULE5_COUNT_RE.test(text) || RULE5_ZH_PAREN_RE.test(text))) {
    pushFinding("rule5", "使用 `·` 代替括号拼装计数、指标或补充说明", true);
  }
  if (ruleSet.has(1) && RULE1_RE.test(text)) {
    pushFinding("rule1", "禁止在界面文案中使用括号解释或中英双注", true);
  }
  if (
    (ruleSet.has(2) || ruleSet.has(4)) &&
    !entry.hasDynamicExpr &&
    !entry.isConditional &&
    !/^正在/.test(text) &&
    !RULE2_METRIC_RE.test(text) &&
    RULE2_PROSE_RE.test(text)
  ) {
    pushFinding(
      ruleSet.has(2) ? "rule2" : "rule4",
      "禁止使用静态冗余解释副标题，小字仅承载动态指标或实时状态",
      true,
    );
  }

  return findings;
}

function isFollowUpExemptFunction(node) {
  let cur = node;
  while (cur) {
    if (ts.isPropertyAssignment(cur) && ts.isIdentifier(cur.name) && cur.name.text === "buildDraft") {
      return true;
    }
    if (
      ts.isFunctionDeclaration(cur) &&
      cur.name &&
      (cur.name.text === "buildBackendFallbackDraft" || cur.name.text === "buildLocalFollowUpDraft")
    ) {
      return true;
    }
    cur = cur.parent;
  }
  return false;
}

function isInsideStyleProp(node) {
  let cur = node;
  while (cur) {
    if (ts.isJsxAttribute(cur)) {
      const name = cur.name.text;
      if (name === "style" || name === "styles") return true;
    }
    if (ts.isJsxElement(cur) || ts.isSourceFile(cur)) break;
    cur = cur.parent;
  }
  return false;
}

function shouldScanConfigObjects(filePath) {
  const norm = filePath.replace(/\\/g, "/");
  return (
    norm.includes("/src/components/") ||
    norm.includes("/src/view/") ||
    norm.startsWith("src/components/") ||
    norm.startsWith("src/view/") ||
    norm.endsWith("/safety-presets.ts") ||
    norm === "safety-presets.ts" ||
    norm.endsWith("/blacklist-presets.ts") ||
    norm === "blacklist-presets.ts" ||
    norm.endsWith("/theme.ts") ||
    norm === "theme.ts" ||
    norm.endsWith("/follow-up.ts") ||
    norm === "follow-up.ts"
  );
}

function isInsideExemptPath(filePath) {
  const norm = filePath.replace(/\\/g, "/");
  return (
    /(?:^|\/)(?:test|types)\//.test(norm) ||
    /\.(?:test|spec)\.[jt]sx?$/.test(norm)
  );
}

export function scanSourceText(sourceText, filePath = "virtual.tsx") {
  if (isInsideExemptPath(filePath)) {
    return {
      filePath,
      violations: [],
      suppressedViolations: [],
      allowPragmaCount: 0,
    };
  }

  const normalizedPath = filePath.replace(/\\/g, "/");
  const isFollowUpFile =
    normalizedPath.endsWith("/follow-up.ts") || normalizedPath === "follow-up.ts";
  const isBlacklistPresets =
    normalizedPath.endsWith("/blacklist-presets.ts") || normalizedPath === "blacklist-presets.ts";
  const isSafetyPresets =
    normalizedPath.endsWith("/safety-presets.ts") || normalizedPath === "safety-presets.ts";
  const scanObjects = shouldScanConfigObjects(normalizedPath);

  const sourceFile = ts.createSourceFile(
    filePath,
    sourceText,
    ts.ScriptTarget.Latest,
    true,
    filePath.endsWith(".ts") ? ts.ScriptKind.TS : ts.ScriptKind.TSX,
  );
  const bindings = collectTypographyBindings(sourceFile);
  const { pragmaLines, allowPragmaCount } = extractPragmaLines(sourceText);

  const allFindings = [];
  const seenKeys = new Set();

  function recordFindings(findings) {
    for (const f of findings) {
      const key = `${f.line}:${f.column}:${f.rule}:${f.text}`;
      if (!seenKeys.has(key)) {
        seenKeys.add(key);
        allFindings.push(f);
      }
    }
  }

  function checkExpr(expr, ruleSet, inCond = false) {
    const entries = extractCopyValues(expr, bindings, inCond, sourceFile);
    for (const entry of entries) {
      recordFindings(evaluateTextAgainstRules(entry, ruleSet, sourceFile, filePath, pragmaLines));
    }
  }

  function visit(node) {
    if (isFollowUpFile && isFollowUpExemptFunction(node)) {
      return;
    }

    // 1. JSX Elements & Self-Closing Elements
    if (ts.isJsxOpeningElement(node) || ts.isJsxSelfClosingElement(node)) {
      const tagName = getJsxTagName(node.tagName);
      for (const attr of node.attributes.properties) {
        if (!ts.isJsxAttribute(attr) || !attr.initializer) continue;
        const propName = attr.name.text;
        if (propName.startsWith("aria-") || propName.startsWith("data-") || EXEMPT_ATTRS.has(propName)) {
          continue;
        }

        const exprNode = ts.isStringLiteral(attr.initializer)
          ? attr.initializer
          : ts.isJsxExpression(attr.initializer) && attr.initializer.expression
            ? attr.initializer.expression
            : null;
        if (!exprNode) continue;

        if (propName === "description" || propName === "subtitle") {
          const rules = SETTING_FIELD_COMPONENTS.has(tagName)
            ? new Set([1, 2, 3, 4, 5])
            : new Set([1, 3, 5]);
          checkExpr(exprNode, rules);
        } else if (propName === "placeholder") {
          checkExpr(exprNode, new Set([1, 3, 5]));
        } else if (propName === "title") {
          if (
            STRUCTURAL_TITLE_COMPONENTS.has(tagName) ||
            bindings.titleTags.has(tagName) ||
            bindings.textTags.has(tagName)
          ) {
            checkExpr(exprNode, new Set([1, 3, 5]));
          } else if (TOOLTIP_ONLY_TITLE_TAGS.has(tagName) || isIconTag(tagName) || /^[a-z]/.test(tagName)) {
            checkExpr(exprNode, new Set([3]));
          } else {
            checkExpr(exprNode, new Set([1, 3, 5]));
          }
        } else if (VISIBLE_COPY_PROPS.has(propName)) {
          checkExpr(exprNode, new Set([1, 3, 5]));
        }
      }
    }

    // 2. JSX Children
    if (ts.isJsxElement(node)) {
      const tagName = getJsxTagName(node.openingElement.tagName);
      if (!SKIP_CHILDREN_TAGS.has(tagName) && !isInsideSkippedContainer(node)) {
        const entries = extractJsxChildrenCopy(
          node,
          bindings,
          isInsideConditionalBranch(node),
          sourceFile,
        );
        let ruleSet = new Set([1, 3, 5]);
        if (
          isSecondaryTypographyText(node, bindings) &&
          hasSiblingSettingControl(node) &&
          !isInsideExcludedSubtitleAncestor(node)
        ) {
          ruleSet = new Set([1, 2, 3, 4, 5]);
        }
        for (const entry of entries) {
          recordFindings(evaluateTextAgainstRules(entry, ruleSet, sourceFile, filePath, pragmaLines));
        }
      }
    }

    // 3. Imperative Modal.* & message.* calls
    if (ts.isCallExpression(node)) {
      const callee = unwrapExpression(node.expression);
      if (ts.isPropertyAccessExpression(callee)) {
        const objName = ts.isIdentifier(callee.expression) ? callee.expression.text : "";
        const methodName = callee.name.text;
        if (/^(?:Modal|modal)$/i.test(objName) && MODAL_METHODS.has(methodName) && node.arguments[0]) {
          const arg0 = unwrapExpression(node.arguments[0]);
          if (ts.isObjectLiteralExpression(arg0)) {
            for (const prop of arg0.properties) {
              if (
                ts.isPropertyAssignment(prop) &&
                ts.isIdentifier(prop.name) &&
                (prop.name.text === "title" ||
                  prop.name.text === "content" ||
                  prop.name.text === "okText" ||
                  prop.name.text === "cancelText")
              ) {
                checkExpr(prop.initializer, new Set([1, 3, 5]));
              }
            }
          }
        } else if (
          /^(?:message|messageApi|antdMessage)$/i.test(objName) &&
          MESSAGE_METHODS.has(methodName) &&
          node.arguments[0]
        ) {
          const arg0 = unwrapExpression(node.arguments[0]);
          if (ts.isObjectLiteralExpression(arg0)) {
            for (const prop of arg0.properties) {
              if (
                ts.isPropertyAssignment(prop) &&
                ts.isIdentifier(prop.name) &&
                prop.name.text === "content"
              ) {
                checkExpr(prop.initializer, new Set([1, 3, 5]));
              }
            }
          } else {
            checkExpr(arg0, new Set([1, 3, 5]));
          }
        }
      }
    }

    // 4. Table columns & UI config objects
    if (scanObjects && ts.isObjectLiteralExpression(node) && !isInsideStyleProp(node)) {
      for (const prop of node.properties) {
        if (!ts.isPropertyAssignment(prop) || !ts.isIdentifier(prop.name)) continue;
        const propName = prop.name.text;
        if (isBlacklistPresets && propName === "keywords") continue;
        if (UI_OBJECT_PROP_NAMES.has(propName)) {
          checkExpr(prop.initializer, new Set([1, 3, 5]));
        }
      }
    }

    // 5. UI Formatters: describeSafetySummary & formatSilentDuration
    if (
      (isSafetyPresets || isFollowUpFile) &&
      ts.isFunctionDeclaration(node) &&
      node.name &&
      (node.name.text === "describeSafetySummary" || node.name.text === "formatSilentDuration") &&
      node.body
    ) {
      function visitReturns(fnNode) {
        if (ts.isReturnStatement(fnNode) && fnNode.expression) {
          checkExpr(fnNode.expression, new Set([1, 3, 5]));
        }
        ts.forEachChild(fnNode, visitReturns);
      }
      visitReturns(node.body);
    }

    ts.forEachChild(node, visit);
  }

  visit(sourceFile);

  const violations = allFindings.filter((f) => !f.suppressed);
  const suppressedViolations = allFindings.filter((f) => f.suppressed);
  return {
    filePath,
    violations,
    suppressedViolations,
    allowPragmaCount,
  };
}

async function collectTsFiles(dir) {
  const entries = await readdir(dir, { withFileTypes: true });
  const files = [];
  for (const entry of entries) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) {
      files.push(...(await collectTsFiles(full)));
    } else if (entry.isFile() && (extname(entry.name) === ".ts" || extname(entry.name) === ".tsx")) {
      files.push(full);
    }
  }
  return files;
}

export function evaluateScanResults(results, { maxAllowPragmas = 0 } = {}) {
  const violations = results.flatMap((r) => r.violations);
  const allowPragmaCount = results.reduce((sum, r) => sum + r.allowPragmaCount, 0);
  const ok = violations.length === 0 && allowPragmaCount <= maxAllowPragmas;
  return {
    ok,
    scannedFiles: results.length,
    violations,
    allowPragmaCount,
  };
}

export async function scanDirectory(rootDir = process.cwd()) {
  const srcDir = resolve(rootDir, "src");
  const allFiles = await collectTsFiles(srcDir);
  const targetFiles = allFiles
    .filter((f) => !isInsideExemptPath(relative(rootDir, f)))
    .sort();
  const results = [];
  for (const absPath of targetFiles) {
    const relPath = relative(rootDir, absPath).split("\\").join("/");
    const text = await readFile(absPath, "utf8");
    results.push(scanSourceText(text, relPath));
  }
  return evaluateScanResults(results, { maxAllowPragmas: 0 });
}

async function main() {
  const rootDir = process.argv[2] ? resolve(process.argv[2]) : process.cwd();
  const summary = await scanDirectory(rootDir);
  if (!summary.ok) {
    if (summary.violations.length > 0) {
      console.error(`Clean UI copy violations (${summary.violations.length}):`);
      for (const v of summary.violations) {
        console.error(`- ${v.file}:${v.line}:${v.column} [${v.rule}] ${v.message} -> ${JSON.stringify(v.text)}`);
      }
    }
    if (summary.allowPragmaCount > 0) {
      console.error(
        `Clean UI copy pragma gate failed: allowPragmaCount=${summary.allowPragmaCount} (expected 0).`,
      );
    }
    process.exit(1);
  }
  console.log(
    `Clean UI copy OK (${summary.scannedFiles} files scanned, 0 violations, allowPragmaCount=0).`,
  );
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await main();
}
