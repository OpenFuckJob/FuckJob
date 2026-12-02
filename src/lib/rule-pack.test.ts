import { describe, expect, it } from "vitest";
import {
  exportSanitizedRulePack,
  mergeRulePackIntoConfig,
  parseBatchCompanyBlacklist,
  parseSanitizedRulePack,
  RULE_PACK_FORMAT,
  RULE_PACK_VERSION,
} from "./rule-pack";
import type { AppRuntimeConfig } from "@/types/app-config";

function createSecretHeavyConfig(): AppRuntimeConfig {
  return {
    schema_version: 2,
    onboarding_completed: true,
    job_filter_config: {
      query: "前端架构师",
      city: 101010100,
      cities: [101010100, 101020100],
      job_type: 0,
      salary: 0,
      experience: [],
      dgree: [],
      industry: [],
      scale: [],
      stage: [],
      keywords: ["React"],
      exclude_keywords: ["外包", "驻场"],
      company_keywords: [],
      company_exclude_keywords: ["软通动力"],
      enable_semantic_filter: false,
      semantic_filter_intent: "PRIVATE_SEMANTIC_SECRET",
      regex_rules: [
        {
          name: "拦截派遣",
          pattern: "(?i)派遣|外派",
          target: "Description",
          mode: "REJECT",
        },
      ],
      min_salary_k: 25,
      max_salary_span_ratio: 2.0,
      exclude_negotiable: true,
      max_greets_per_company: 2,
    },
    platform_filter_config: {
      boss: {
        active_filter_enabled: true,
        active_threshold: "this_week",
        exclude_headhunter_jobs: false,
      },
      liepin: {
        dq: null,
        salary_code: null,
        pub_time: null,
        work_year_code: null,
        comp_tag: [],
      },
    },
    llm_config: {
      provider: "openai",
      base_url: "https://secret-llm.internal.example/v1",
      model: "sk-secret-model-leak-check",
      insecure: false,
    },
    llm_fallbacks: [
      {
        id: "backup-secret",
        label: "sk-live-secret-api-key-123456",
        provider: "deepseek",
        base_url: "https://backup.secret.example",
        model: "deepseek-chat",
        insecure: false,
        enabled: true,
      },
    ],
    llm_retry_config: {
      network_retry_attempts: 2,
      retry_base_delay_ms: 500,
      request_timeout_seconds: 120,
    },
    greet_config: {
      enable_llm: true,
      reply_prompt: "SECRET_GREET_PROMPT_DO_NOT_EXPORT",
      default_template: [{ resource_type: "Text", content: "PRIVATE_GREET_TEXT", enabled: true }],
    },
    replay_config: {
      enable_template_reply: false,
      templates: [],
      enable_llm: true,
      reply_prompt: "SECRET_REPLY_PROMPT",
      background_context: "期望薪资底线 40W，手机号 13800138000",
      enable_auto_send_resume: false,
      max_auto_replies: 5,
      max_reply_chars: 200,
      dry_run: false,
    },
    notification_config: {
      enabled: true,
      provider: "feishu",
      webhook_url: "https://open.feishu.cn/open-apis/bot/v2/hook/secret-token-99999",
      notify_manual_review: true,
      notify_risk_alert: true,
      notify_hr_reply: true,
    },
    browser_config: {
      user_data_dir: "/Users/alice/private-chrome-profile",
      chrome_exe_path: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
      max_parallel_tasks: 3,
    },
    resume_config: {
      inject_llm_context: true,
      resume_path: "/Users/alice/Documents/张三_高级前端简历_2026.pdf",
      resume_content: "张三 电话 13800138000 邮箱 alice@example.com 身份证 110101199001011234",
      liepin_attachment_resume_name: "张三_核心简历.pdf",
      boss_attachment_resume_name: "张三_BOSS简历.pdf",
    },
    global_company_blacklist: ["中软国际", "博彦科技"],
  };
}

describe("parseBatchCompanyBlacklist", () => {
  it("parses mixed line endings and Chinese/English delimiters with case-insensitive dedupe", () => {
    const raw = "软通动力\r\n中软国际, 博彦科技，法本信息、东软; 微创软件；\n  acme corp \nACME CORP\n软通动力 ";
    expect(parseBatchCompanyBlacklist(raw)).toEqual([
      "软通动力",
      "中软国际",
      "博彦科技",
      "法本信息",
      "东软",
      "微创软件",
      "acme corp",
    ]);
  });

  it("handles CSV with header row and quoted first column containing commas and escaped quotes", () => {
    const csv = [
      "\uFEFF公司名,拉黑原因,来源",
      '"Acme, Inc.",外包,人工',
      '"Foo ""Bar"", Ltd",派遣,导入',
      "中软国际,驻场,社区",
      '"acme, inc.",重复,社区',
    ].join("\r\n");

    expect(parseBatchCompanyBlacklist(csv)).toEqual([
      "Acme, Inc.",
      'Foo "Bar", Ltd',
      "中软国际",
    ]);
  });

  it("skips single-column header rows such as company / 名称 and parses headerless quoted CSV", () => {
    expect(parseBatchCompanyBlacklist("company\nAlpha Tech\nBeta Corp")).toEqual([
      "Alpha Tech",
      "Beta Corp",
    ]);
    expect(parseBatchCompanyBlacklist("名称\n法本信息\n博彦科技")).toEqual([
      "法本信息",
      "博彦科技",
    ]);
    expect(parseBatchCompanyBlacklist('"Acme, Inc.",外包备注\n"Beta, LLC"')).toEqual([
      "Acme, Inc.",
      "Beta, LLC",
    ]);
  });

  it("returns empty array for blank input or header-only content", () => {
    expect(parseBatchCompanyBlacklist("   \r\n  ")).toEqual([]);
    expect(parseBatchCompanyBlacklist("公司名,备注")).toEqual([]);
  });
});

describe("exportSanitizedRulePack", () => {
  it("exports versioned rule pack JSON with strictly zero resume, API key, webhook, or local path leaks", () => {
    const config = createSecretHeavyConfig();
    const fixedDate = new Date("2026-12-02T03:00:00.000Z");
    const json = exportSanitizedRulePack(config, fixedDate);
    const parsed = JSON.parse(json) as Record<string, unknown>;

    expect(parsed).toEqual({
      format: RULE_PACK_FORMAT,
      version: RULE_PACK_VERSION,
      exported_at: "2026-12-02T03:00:00.000Z",
      exclude_keywords: ["外包", "驻场"],
      company_exclude_keywords: ["软通动力"],
      global_company_blacklist: ["中软国际", "博彦科技"],
      min_salary_k: 25,
      max_salary_span_ratio: 2,
      exclude_negotiable: true,
      max_greets_per_company: 2,
      regex_rules: [
        {
          name: "拦截派遣",
          pattern: "(?i)派遣|外派",
          target: "Description",
          mode: "REJECT",
        },
      ],
    });

    // Strict zero-secret assertions
    for (const forbidden of [
      "张三",
      "13800138000",
      "alice@example.com",
      "110101199001011234",
      "resume_content",
      "resume_path",
      "/Users/alice",
      "Google Chrome",
      "feishu",
      "secret-token",
      "webhook_url",
      "sk-live-secret",
      "secret-llm",
      "SECRET_GREET_PROMPT",
      "SECRET_REPLY_PROMPT",
      "PRIVATE_SEMANTIC_SECRET",
    ]) {
      expect(json).not.toContain(forbidden);
    }
  });
});

describe("parseSanitizedRulePack", () => {
  it("strips unexpected or sensitive extra fields cleanly", () => {
    const raw = JSON.stringify({
      format: "offerflow-rule-pack",
      version: 1,
      exported_at: "2026-12-02T00:00:00Z",
      exclude_keywords: ["外包", " 外包 ", "OD"],
      company_exclude_keywords: ["软通动力"],
      global_company_blacklist: ["中软国际", "中软国际"],
      min_salary_k: 20,
      max_salary_span_ratio: 2.5,
      exclude_negotiable: true,
      max_greets_per_company: 3,
      regex_rules: [
        {
          name: "屏蔽派遣",
          pattern: "劳务派遣",
          target: "Title",
          mode: "REJECT",
          injected_extra: "should_be_stripped",
        },
      ],
      resume_content: "SHOULD_NOT_APPEAR",
      webhook_url: "https://evil.example/hook",
      api_key: "sk-should-be-stripped",
    });

    const parsed = parseSanitizedRulePack(raw);
    expect(parsed).toEqual({
      format: "offerflow-rule-pack",
      version: 1,
      exported_at: "2026-12-02T00:00:00Z",
      exclude_keywords: ["外包", "OD"],
      company_exclude_keywords: ["软通动力"],
      global_company_blacklist: ["中软国际"],
      min_salary_k: 20,
      max_salary_span_ratio: 2.5,
      exclude_negotiable: true,
      max_greets_per_company: 3,
      regex_rules: [
        {
          name: "屏蔽派遣",
          pattern: "劳务派遣",
          target: "Title",
          mode: "REJECT",
        },
      ],
    });
    expect("resume_content" in parsed).toBe(false);
    expect("webhook_url" in parsed).toBe(false);
    expect("api_key" in parsed).toBe(false);
  });

  it("throws readable Chinese errors for malformed JSON, wrong format, or bad schema", () => {
    expect(() => parseSanitizedRulePack("  ")).toThrow("规则包内容为空");
    expect(() => parseSanitizedRulePack("{not valid json")).toThrow("规则包 JSON 格式无效");
    expect(() => parseSanitizedRulePack("[]")).toThrow("顶层必须是 JSON 对象");
    expect(() => parseSanitizedRulePack(JSON.stringify({ format: "other", version: 1 }))).toThrow(
      "不支持的规则包格式",
    );
    expect(() =>
      parseSanitizedRulePack(JSON.stringify({ format: "offerflow-rule-pack", version: 99 })),
    ).toThrow("不支持的规则包版本");
    expect(() =>
      parseSanitizedRulePack(
        JSON.stringify({
          format: "offerflow-rule-pack",
          version: 1,
          regex_rules: [{ name: "bad", pattern: "abc", target: "InvalidTarget", mode: "REJECT" }],
        }),
      ),
    ).toThrow("target 无效");
  });
});

describe("mergeRulePackIntoConfig", () => {
  it("incrementally merges keywords, global blacklist, regex rules, and unset guards without clobbering existing values", () => {
    const base = createSecretHeavyConfig();
    base.job_filter_config.min_salary_k = 30;
    base.job_filter_config.max_salary_span_ratio = null;
    base.job_filter_config.exclude_negotiable = false;
    base.job_filter_config.max_greets_per_company = 0;

    const pack = parseSanitizedRulePack(
      JSON.stringify({
        format: "offerflow-rule-pack",
        version: 1,
        exclude_keywords: ["外包", "招转培"],
        company_exclude_keywords: ["软通动力", "法本信息"],
        global_company_blacklist: ["中软国际", "科锐国际"],
        min_salary_k: 18, // should NOT clobber existing 30
        max_salary_span_ratio: 2.0, // existing is null -> should adopt
        exclude_negotiable: true, // existing is false -> should adopt
        max_greets_per_company: 3, // existing is 0 -> should adopt
        regex_rules: [
          // duplicate of existing rule -> should skip
          {
            name: "重复规则",
            pattern: "(?i)派遣|外派",
            target: "Description",
            mode: "REJECT",
          },
          // new rule -> should append
          {
            name: "排除电销",
            pattern: "电话销售|电销",
            target: "Title",
            mode: "REJECT",
          },
        ],
      }),
    );

    const merged = mergeRulePackIntoConfig(base, pack);

    expect(merged.jobFilterPatch.exclude_keywords).toEqual(["外包", "驻场", "招转培"]);
    expect(merged.jobFilterPatch.company_exclude_keywords).toEqual(["软通动力", "法本信息"]);
    expect(merged.globalBlacklist).toEqual(["中软国际", "博彦科技", "科锐国际"]);
    expect(merged.jobFilterPatch.regex_rules).toHaveLength(2);
    expect(merged.jobFilterPatch.regex_rules?.[1].name).toBe("排除电销");
    // Existing min_salary_k=30 preserved (not in patch)
    expect(merged.jobFilterPatch.min_salary_k).toBeUndefined();
    // Unset scalar guards adopted
    expect(merged.jobFilterPatch.max_salary_span_ratio).toBe(2.0);
    expect(merged.jobFilterPatch.exclude_negotiable).toBe(true);
    expect(merged.jobFilterPatch.max_greets_per_company).toBe(3);
    // 1 exclude + 1 company_exclude + 1 global + 1 regex + 3 scalar guards = 7
    expect(merged.addedCount).toBe(7);

    // Re-importing the exact same pack after applying produces 0 additions
    const afterApply: AppRuntimeConfig = {
      ...base,
      global_company_blacklist: merged.globalBlacklist,
      job_filter_config: {
        ...base.job_filter_config,
        ...merged.jobFilterPatch,
      },
    };
    const secondMerge = mergeRulePackIntoConfig(afterApply, pack);
    expect(secondMerge.addedCount).toBe(0);
  });
});
