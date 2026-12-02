import { mergeUniqueKeywords } from "@/lib/blacklist-presets";
import type {
  AppRuntimeConfig,
  JobFilterConfig,
  MatchTarget,
  RegexRule,
  RuleMode,
} from "@/types/app-config";

export const RULE_PACK_FORMAT = "offerflow-rule-pack" as const;
export const RULE_PACK_VERSION = 1 as const;

const VALID_MATCH_TARGETS: ReadonlySet<MatchTarget> = new Set([
  "Title",
  "Company",
  "Description",
  "All",
]);

const VALID_RULE_MODES: ReadonlySet<RuleMode> = new Set(["ACCEPT", "REJECT"]);

const BLACKLIST_HEADER_RE =
  /^(公司名|公司名称|企业名|企业名称|公司|名称|单位名称|屏蔽公司|公司黑名单|黑名单|company|company[_\s-]?name|name|blacklist)$/i;

export interface SanitizedRulePack {
  format: typeof RULE_PACK_FORMAT;
  version: typeof RULE_PACK_VERSION;
  exported_at: string;
  exclude_keywords: string[];
  company_exclude_keywords: string[];
  global_company_blacklist: string[];
  min_salary_k: number | null;
  max_salary_span_ratio: number | null;
  exclude_negotiable: boolean;
  max_greets_per_company: number;
  regex_rules: RegexRule[];
}

export interface ParsedRulePack {
  format: typeof RULE_PACK_FORMAT;
  version: typeof RULE_PACK_VERSION;
  exported_at?: string;
  exclude_keywords: string[];
  company_exclude_keywords: string[];
  global_company_blacklist: string[];
  min_salary_k: number | null;
  max_salary_span_ratio: number | null;
  exclude_negotiable: boolean;
  max_greets_per_company: number;
  regex_rules: RegexRule[];
}

interface CsvCell {
  value: string;
  quoted: boolean;
}

function parseDelimitedRow(line: string, delimiter: string): CsvCell[] {
  const cells: CsvCell[] = [];
  let index = 0;
  const len = line.length;

  while (index <= len) {
    while (index < len && line[index] === " " && delimiter !== " ") {
      index += 1;
    }

    if (index < len && line[index] === '"') {
      index += 1;
      let value = "";
      while (index < len) {
        if (line[index] === '"') {
          if (index + 1 < len && line[index + 1] === '"') {
            value += '"';
            index += 2;
          } else {
            index += 1;
            break;
          }
        } else {
          value += line[index];
          index += 1;
        }
      }
      while (index < len && line[index] !== delimiter) {
        index += 1;
      }
      cells.push({ value: value.trim(), quoted: true });
      if (index < len && line[index] === delimiter) {
        index += 1;
      } else {
        break;
      }
    } else {
      let value = "";
      while (index < len && line[index] !== delimiter) {
        value += line[index];
        index += 1;
      }
      cells.push({ value: value.trim(), quoted: false });
      if (index < len && line[index] === delimiter) {
        index += 1;
      } else {
        break;
      }
    }
  }

  return cells;
}

function stripOuterQuotes(token: string): string {
  const trimmed = token.trim();
  if (
    trimmed.length >= 2 &&
    ((trimmed.startsWith('"') && trimmed.endsWith('"')) ||
      (trimmed.startsWith("'") && trimmed.endsWith("'")))
  ) {
    return trimmed.slice(1, -1).replace(/""/g, '"').trim();
  }
  return trimmed;
}

function detectCsvHeaderDelimiter(line: string): string | null {
  for (const delimiter of [",", "\t", ";"]) {
    if (!line.includes(delimiter)) continue;
    const cells = parseDelimitedRow(line, delimiter);
    if (cells.length >= 2 && BLACKLIST_HEADER_RE.test(cells[0].value)) {
      return delimiter;
    }
  }
  return null;
}

/**
 * 解析批量粘贴或 `.txt` / `.csv` 文件中的屏蔽公司名单：
 * - 支持 `\r\n` / `\n`、中英文逗号（`,` / `，`）、顿号（`、`）、中英文分号（`;` / `；`）与制表符
 * - 支持 CSV 首列双引号转义（如 `"Acme, Inc.",备注`）
 * - 自动跳过表头行（如 `公司名` / `company` / `名称` 等）
 * - 去除首尾空白并按大小写不敏感去重，保留首次出现顺序与写法
 */
export function parseBatchCompanyBlacklist(raw: string): string[] {
  const normalized = raw.replace(/^\uFEFF/, "");
  const lines = normalized
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0);

  if (lines.length === 0) return [];

  let startIndex = 0;
  const csvDelimiter = detectCsvHeaderDelimiter(lines[0]);
  if (csvDelimiter !== null) {
    startIndex = 1;
  } else {
    const firstCandidate = stripOuterQuotes(lines[0]);
    if (BLACKLIST_HEADER_RE.test(firstCandidate)) {
      startIndex = 1;
    }
  }

  const extracted: string[] = [];

  for (let i = startIndex; i < lines.length; i += 1) {
    const line = lines[i];

    if (csvDelimiter !== null) {
      const cells = parseDelimitedRow(line, csvDelimiter);
      if (cells[0]?.value) extracted.push(cells[0].value);
      continue;
    }

    if (line.startsWith('"')) {
      const cells = parseDelimitedRow(line, ",");
      if (cells.length === 1) {
        if (cells[0].value) extracted.push(cells[0].value);
      } else if (
        cells.length > 1 &&
        cells[0].quoted &&
        cells.slice(1).every((cell) => !cell.quoted)
      ) {
        // 无表头 CSV 的首列带引号行（如 `"Acme, Inc.",外包`），仅提取首列公司名
        if (cells[0].value) extracted.push(cells[0].value);
      } else {
        for (const cell of cells) {
          if (cell.quoted) {
            if (cell.value) extracted.push(cell.value);
          } else {
            for (const part of cell.value.split(/[，、;；\t]+/)) {
              const cleaned = stripOuterQuotes(part);
              if (cleaned) extracted.push(cleaned);
            }
          }
        }
      }
      continue;
    }

    for (const part of line.split(/[,，、;；\t]+/)) {
      const cleaned = stripOuterQuotes(part);
      if (cleaned) extracted.push(cleaned);
    }
  }

  return mergeUniqueKeywords([], extracted);
}

/**
 * 导出脱敏规则包 JSON：仅包含筛选黑名单、薪资护栏与正则规则，
 * 严格排除简历、模型配置/API Key、Webhook URL 与本机路径。
 */
export function exportSanitizedRulePack(
  config: AppRuntimeConfig,
  now: Date = new Date(),
): string {
  const filter = config.job_filter_config;
  const pack: SanitizedRulePack = {
    format: RULE_PACK_FORMAT,
    version: RULE_PACK_VERSION,
    exported_at: now.toISOString(),
    exclude_keywords: mergeUniqueKeywords([], filter.exclude_keywords),
    company_exclude_keywords: mergeUniqueKeywords([], filter.company_exclude_keywords),
    global_company_blacklist: mergeUniqueKeywords([], config.global_company_blacklist),
    min_salary_k:
      typeof filter.min_salary_k === "number" &&
      Number.isFinite(filter.min_salary_k) &&
      filter.min_salary_k > 0
        ? Math.round(filter.min_salary_k)
        : null,
    max_salary_span_ratio:
      typeof filter.max_salary_span_ratio === "number" &&
      Number.isFinite(filter.max_salary_span_ratio) &&
      filter.max_salary_span_ratio > 0
        ? filter.max_salary_span_ratio
        : null,
    exclude_negotiable: Boolean(filter.exclude_negotiable),
    max_greets_per_company:
      typeof filter.max_greets_per_company === "number" &&
      Number.isFinite(filter.max_greets_per_company) &&
      filter.max_greets_per_company > 0
        ? Math.floor(filter.max_greets_per_company)
        : 0,
    regex_rules: (filter.regex_rules ?? [])
      .filter((rule) => typeof rule.pattern === "string" && rule.pattern.trim().length > 0)
      .map((rule) => ({
        name: typeof rule.name === "string" ? rule.name : "",
        pattern: rule.pattern,
        target: rule.target,
        mode: rule.mode,
      })),
  };

  return JSON.stringify(pack, null, 2);
}

function parseStringArrayField(value: unknown, fieldName: string): string[] {
  if (value === undefined || value === null) return [];
  if (!Array.isArray(value) || value.some((item) => typeof item !== "string")) {
    throw new Error(`规则包字段 ${fieldName} 必须是字符串数组`);
  }
  return mergeUniqueKeywords([], value as string[]);
}

function parseNullablePositiveNumber(
  value: unknown,
  fieldName: string,
  roundInt: boolean,
): number | null {
  if (value === undefined || value === null) return null;
  if (typeof value !== "number" || !Number.isFinite(value) || value < 0) {
    throw new Error(`规则包字段 ${fieldName} 必须是非负数字或 null`);
  }
  if (value === 0) return null;
  return roundInt ? Math.round(value) : value;
}

function parseRegexRulesField(value: unknown): RegexRule[] {
  if (value === undefined || value === null) return [];
  if (!Array.isArray(value)) {
    throw new Error("规则包字段 regex_rules 必须是数组");
  }

  const rules: RegexRule[] = [];
  for (const [index, entry] of value.entries()) {
    if (!entry || typeof entry !== "object" || Array.isArray(entry)) {
      throw new Error(`规则包第 ${index + 1} 条正则规则格式无效`);
    }
    const item = entry as Record<string, unknown>;
    if (typeof item.pattern !== "string" || !item.pattern.trim()) {
      throw new Error(`规则包第 ${index + 1} 条正则规则缺少有效的 pattern`);
    }
    if (typeof item.target !== "string" || !VALID_MATCH_TARGETS.has(item.target as MatchTarget)) {
      throw new Error(`规则包第 ${index + 1} 条正则规则的 target 无效`);
    }
    if (typeof item.mode !== "string" || !VALID_RULE_MODES.has(item.mode as RuleMode)) {
      throw new Error(`规则包第 ${index + 1} 条正则规则的 mode 无效`);
    }
    const name = item.name === undefined || item.name === null ? "" : item.name;
    if (typeof name !== "string") {
      throw new Error(`规则包第 ${index + 1} 条正则规则的 name 必须是字符串`);
    }
    rules.push({
      name: name.trim(),
      pattern: item.pattern,
      target: item.target as MatchTarget,
      mode: item.mode as RuleMode,
    });
  }

  return rules;
}

/**
 * 解析并校验脱敏规则包 JSON，严格丢弃白名单外的任意多余字段。
 */
export function parseSanitizedRulePack(raw: string): ParsedRulePack {
  const trimmed = raw.trim();
  if (!trimmed) {
    throw new Error("规则包内容为空，请粘贴或选择 JSON 文件");
  }

  let parsed: unknown;
  try {
    parsed = JSON.parse(trimmed);
  } catch {
    throw new Error("规则包 JSON 格式无效，请检查内容是否完整");
  }

  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error("规则包格式无效：顶层必须是 JSON 对象");
  }

  const obj = parsed as Record<string, unknown>;

  if (obj.format !== RULE_PACK_FORMAT) {
    throw new Error("不支持的规则包格式，请确认文件导出自 OfferFlow 脱敏规则包");
  }

  if (obj.version !== RULE_PACK_VERSION) {
    throw new Error(`不支持的规则包版本：${String(obj.version ?? "未知")}`);
  }

  const exclude_keywords = parseStringArrayField(obj.exclude_keywords, "exclude_keywords");
  const company_exclude_keywords = parseStringArrayField(
    obj.company_exclude_keywords,
    "company_exclude_keywords",
  );
  const global_company_blacklist = parseStringArrayField(
    obj.global_company_blacklist,
    "global_company_blacklist",
  );
  const min_salary_k = parseNullablePositiveNumber(obj.min_salary_k, "min_salary_k", true);
  const max_salary_span_ratio = parseNullablePositiveNumber(
    obj.max_salary_span_ratio,
    "max_salary_span_ratio",
    false,
  );

  if (obj.exclude_negotiable !== undefined && typeof obj.exclude_negotiable !== "boolean") {
    throw new Error("规则包字段 exclude_negotiable 必须是布尔值");
  }
  const exclude_negotiable = Boolean(obj.exclude_negotiable);

  let max_greets_per_company = 0;
  if (obj.max_greets_per_company !== undefined && obj.max_greets_per_company !== null) {
    if (
      typeof obj.max_greets_per_company !== "number" ||
      !Number.isFinite(obj.max_greets_per_company) ||
      obj.max_greets_per_company < 0
    ) {
      throw new Error("规则包字段 max_greets_per_company 必须是非负数字");
    }
    max_greets_per_company = Math.floor(obj.max_greets_per_company);
  }

  const regex_rules = parseRegexRulesField(obj.regex_rules);

  const result: ParsedRulePack = {
    format: RULE_PACK_FORMAT,
    version: RULE_PACK_VERSION,
    ...(typeof obj.exported_at === "string" ? { exported_at: obj.exported_at } : {}),
    exclude_keywords,
    company_exclude_keywords,
    global_company_blacklist,
    min_salary_k,
    max_salary_span_ratio,
    exclude_negotiable,
    max_greets_per_company,
    regex_rules,
  };

  return result;
}

function regexRuleKey(rule: Pick<RegexRule, "target" | "mode" | "pattern">): string {
  return `${rule.target}::${rule.mode}::${rule.pattern.trim()}`;
}

/**
 * 将解析后的规则包增量合并到当前配置，不会覆盖已有过滤词、黑名单、正则与已设护栏值。
 */
export function mergeRulePackIntoConfig(
  config: AppRuntimeConfig,
  pack: ParsedRulePack,
): {
  jobFilterPatch: Partial<JobFilterConfig>;
  globalBlacklist: string[];
  addedCount: number;
} {
  const filter = config.job_filter_config;
  const existingExcludeNorm = mergeUniqueKeywords([], filter.exclude_keywords);
  const nextExclude = mergeUniqueKeywords(filter.exclude_keywords, pack.exclude_keywords);
  const addedExclude = Math.max(0, nextExclude.length - existingExcludeNorm.length);

  const existingCompanyExcludeNorm = mergeUniqueKeywords([], filter.company_exclude_keywords);
  const nextCompanyExclude = mergeUniqueKeywords(
    filter.company_exclude_keywords,
    pack.company_exclude_keywords,
  );
  const addedCompanyExclude = Math.max(
    0,
    nextCompanyExclude.length - existingCompanyExcludeNorm.length,
  );

  const existingGlobalNorm = mergeUniqueKeywords([], config.global_company_blacklist);
  const nextGlobalBlacklist = mergeUniqueKeywords(
    config.global_company_blacklist,
    pack.global_company_blacklist,
  );
  const addedGlobal = Math.max(0, nextGlobalBlacklist.length - existingGlobalNorm.length);

  const existingRules = filter.regex_rules ?? [];
  const seenRuleKeys = new Set(existingRules.map(regexRuleKey));
  const incomingUniqueRules: RegexRule[] = [];
  for (const rule of pack.regex_rules) {
    const key = regexRuleKey(rule);
    if (seenRuleKeys.has(key)) continue;
    seenRuleKeys.add(key);
    incomingUniqueRules.push({
      name: rule.name,
      pattern: rule.pattern,
      target: rule.target,
      mode: rule.mode,
    });
  }
  const nextRegexRules = [...existingRules, ...incomingUniqueRules];

  const jobFilterPatch: Partial<JobFilterConfig> = {
    exclude_keywords: nextExclude,
    company_exclude_keywords: nextCompanyExclude,
    regex_rules: nextRegexRules,
  };

  let addedScalars = 0;

  if (
    (filter.min_salary_k == null || filter.min_salary_k <= 0) &&
    pack.min_salary_k != null &&
    pack.min_salary_k > 0
  ) {
    jobFilterPatch.min_salary_k = pack.min_salary_k;
    addedScalars += 1;
  }

  if (
    (filter.max_salary_span_ratio == null || filter.max_salary_span_ratio <= 0) &&
    pack.max_salary_span_ratio != null &&
    pack.max_salary_span_ratio > 0
  ) {
    jobFilterPatch.max_salary_span_ratio = pack.max_salary_span_ratio;
    addedScalars += 1;
  }

  if (!filter.exclude_negotiable && pack.exclude_negotiable) {
    jobFilterPatch.exclude_negotiable = true;
    addedScalars += 1;
  }

  if (
    (!filter.max_greets_per_company || filter.max_greets_per_company <= 0) &&
    pack.max_greets_per_company > 0
  ) {
    jobFilterPatch.max_greets_per_company = pack.max_greets_per_company;
    addedScalars += 1;
  }

  const addedCount =
    addedExclude + addedCompanyExclude + addedGlobal + incomingUniqueRules.length + addedScalars;

  return {
    jobFilterPatch,
    globalBlacklist: nextGlobalBlacklist,
    addedCount,
  };
}
