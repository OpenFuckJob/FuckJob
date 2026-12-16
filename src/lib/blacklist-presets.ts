export interface BlacklistPreset {
  id: string;
  label: string;
  description: string;
  target: "exclude_keywords" | "company_exclude_keywords";
  keywords: string[];
}

/** 面向国内招聘平台高频痛点的反噪黑名单预设包，点击即可增量合并进筛选词列表 */
export const BLACKLIST_PRESETS: BlacklistPreset[] = [
  {
    id: "outsource_companies",
    label: "常见 IT 外包公司",
    description: "过滤大型人力外包与驻场服务商",
    target: "company_exclude_keywords",
    keywords: [
      "软通动力",
      "中软国际",
      "博彦科技",
      "法本信息",
      "文思海辉",
      "东软",
      "润和软件",
      "诚迈科技",
      "外企德科",
      "科锐国际",
      "亿达信息",
      "微创软件",
      "易思博",
      "信必优",
      "神州信息",
    ],
  },
  {
    id: "outsource_titles",
    label: "外包 / 驻场 / OD 词",
    description: "在标题阶段直接跳过外包与派遣类岗位",
    target: "exclude_keywords",
    keywords: ["外包", "驻场", "外派", "劳务派遣", "OD", "人力外包", "项目外包"],
  },
  {
    id: "training_scam",
    label: "招转培 / 培训贷高危词",
    description: "拦截学徒、实训、零基础包教等引流帖",
    target: "exclude_keywords",
    keywords: ["招转培", "岗前实训", "带薪培训", "零基础包教", "学徒", "实训生", "转行培训"],
  },
  {
    id: "sales_disguised",
    label: "电销 / 保险 / 伪文员词",
    description: "拦截伪装成技术或运营岗的电销/保险岗位",
    target: "exclude_keywords",
    keywords: ["电销", "电话销售", "保险代理", "理财顾问", "网销", "邀约客服", "地推", "贷款专员"],
  },
];

/** 增量去重合并筛选词：保留已有词顺序与大小写，按小写去重并忽略空白 */
export function mergeUniqueKeywords(
  existing: string[] | undefined,
  incoming: string[] | undefined,
): string[] {
  const result: string[] = [];
  const seen = new Set<string>();
  for (const raw of [...(existing ?? []), ...(incoming ?? [])]) {
    const trimmed = raw.trim();
    if (!trimmed) continue;
    const key = trimmed.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    result.push(trimmed);
  }
  return result;
}

export interface JobRiskSignal {
  kind: "outsourcing" | "training";
  label: string;
  matched: string;
}

const EXTRA_OUTSOURCING_PHRASES = ["驻场开发", "第三方派遣", "甲方驻场"] as const;

const OUTSOURCING_NEGATION_RE =
  /非\s*华为\s*od|非劳务派遣|不是外包|非外包|不外包|无外包|非驻场|不驻场|非外派|非派遣|非\s*od/gi;

function stripOutsourcingNegations(text: string): string {
  return text.replace(OUTSOURCING_NEGATION_RE, " ");
}

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

interface CompiledRiskKeyword {
  raw: string;
  lower: string;
  boundaryRe: RegExp | null;
}

function compileRiskKeywords(keywords: readonly string[]): CompiledRiskKeyword[] {
  const compiled: CompiledRiskKeyword[] = [];
  for (const raw of keywords) {
    const lower = raw.trim().toLowerCase();
    if (!lower) continue;
    const boundaryRe = /^[a-z0-9]+$/.test(lower)
      ? new RegExp(`(?<![a-z0-9])${escapeRegExp(lower)}(?![a-z0-9])`, "i")
      : null;
    compiled.push({ raw, lower, boundaryRe });
  }
  return compiled;
}

function matchesCompiledRiskKeyword(normalizedText: string, kw: CompiledRiskKeyword): boolean {
  return kw.boundaryRe ? kw.boundaryRe.test(normalizedText) : normalizedText.includes(kw.lower);
}

function getPresetKeywords(id: string): string[] {
  return BLACKLIST_PRESETS.find((preset) => preset.id === id)?.keywords ?? [];
}

const COMPILED_OUTSOURCE_COMPANIES = compileRiskKeywords(getPresetKeywords("outsource_companies"));
const COMPILED_OUTSOURCE_TITLES = compileRiskKeywords([
  ...EXTRA_OUTSOURCING_PHRASES,
  ...getPresetKeywords("outsource_titles"),
]);
const COMPILED_TRAINING_KEYWORDS = compileRiskKeywords(getPresetKeywords("training_scam"));

/**
 * 零 LLM 岗位风险信号识别：复用内置外包与招转培词表，支持否定词免疫与 ASCII 词边界匹配。
 * 最多返回一条「外包风险」和一条「招转培风险」。
 */
export function detectJobRiskSignals(job: {
  title?: string | null;
  company_name?: string | null;
  detail?: string | null;
}): JobRiskSignal[] {
  const rawTitle = (job.title ?? "").trim();
  const rawCompany = (job.company_name ?? "").trim();
  const rawDetail = (job.detail ?? "").trim();
  if (!rawTitle && !rawCompany && !rawDetail) return [];

  const companyLower = stripOutsourcingNegations(rawCompany).toLowerCase();
  const titleLower = stripOutsourcingNegations(rawTitle).toLowerCase();
  const detailLower = stripOutsourcingNegations(rawDetail).toLowerCase();
  const combinedLower = [titleLower, companyLower, detailLower].filter(Boolean).join(" ");

  const signals: JobRiskSignal[] = [];

  let outsourcingMatched: string | null = null;
  for (const company of COMPILED_OUTSOURCE_COMPANIES) {
    if (
      matchesCompiledRiskKeyword(companyLower, company) ||
      matchesCompiledRiskKeyword(titleLower, company)
    ) {
      outsourcingMatched = company.raw;
      break;
    }
  }
  if (!outsourcingMatched) {
    for (const kw of COMPILED_OUTSOURCE_TITLES) {
      if (matchesCompiledRiskKeyword(combinedLower, kw)) {
        outsourcingMatched = kw.raw;
        break;
      }
    }
  }
  if (outsourcingMatched) {
    signals.push({
      kind: "outsourcing",
      label: "外包风险",
      matched: outsourcingMatched,
    });
  }

  for (const kw of COMPILED_TRAINING_KEYWORDS) {
    if (matchesCompiledRiskKeyword(combinedLower, kw)) {
      signals.push({
        kind: "training",
        label: "招转培风险",
        matched: kw.raw,
      });
      break;
    }
  }

  return signals;
}
