import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  Alert,
  Button,
  Card,
  Cascader,
  Col,
  Collapse,
  Divider,
  Empty,
  Form,
  Input,
  Row,
  Segmented,
  Select,
  Slider,
  Space,
  Switch,
  Typography,
} from "antd";
import {
  ControlOutlined,
  DeleteOutlined,
  DollarOutlined,
  PlusOutlined,
  ProductOutlined,
  RobotOutlined,
  StopOutlined,
} from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import {
  DEFAULT_SEMANTIC_MATCH_THRESHOLD,
  MAX_SEMANTIC_MATCH_THRESHOLD,
  MIN_SEMANTIC_MATCH_THRESHOLD,
  getEffectiveCities,
  type AppRuntimeConfig,
  type JobFilterConfig,
  type JobProfile,
  type MatchTarget,
  type PlatformFilterConfig,
  type RegexRule,
  type RuleMode,
} from "@/types/app-config";
import { commandErrorMessage, type CommandResult } from "@/types/command";
import { BLACKLIST_PRESETS, mergeUniqueKeywords } from "@/lib/blacklist-presets";
import {
  cityTreeOptions,
  degreeOptions,
  experienceOptions,
  findCityPaths,
  industryTreeOptions,
  jobTypeOptions,
  normalizeCityCascaderChange,
  salaryOptions,
  scaleOptions,
  stageOptions,
} from "@/lib/constants";
import { NumberField } from "@/components/NumberField";
import { SettingGroup, SettingToggle } from "@/components/SettingField";
import { GlobalBlacklistSection } from "./GlobalBlacklistSection";
import Job51FilterSection from "./Job51FilterSection";

const { Title, Text } = Typography;

type ParsedKeywordFilters = Pick<
  JobFilterConfig,
  | "keywords"
  | "exclude_keywords"
  | "company_keywords"
  | "company_exclude_keywords"
>;

const normalizeMultiSelectCodes = (values: number[]) => {
  if (values.includes(0)) return [];
  return Array.from(new Set(values.filter((value) => value !== 0)));
};

const bossActiveThresholdOptions: Array<{
  value: PlatformFilterConfig["boss"]["active_threshold"];
  label: string;
}> = [
  { value: "online", label: "当前在线" },
  { value: "just_active", label: "刚刚活跃" },
  { value: "three_days", label: "3日内" },
  { value: "this_week", label: "本周内" },
  { value: "two_weeks", label: "2周内" },
  { value: "this_month", label: "本月内" },
  { value: "three_months", label: "3月内" },
  { value: "half_year", label: "半年内" },
];

/** 将历史配置中重复/细碎的活跃度档位平滑映射到精简后的 8 档 */
function normalizeBossActiveThreshold(
  value: PlatformFilterConfig["boss"]["active_threshold"],
): PlatformFilterConfig["boss"]["active_threshold"] {
  switch (value) {
    case "seven_days":
    case "seven_days_text":
    case "disabled":
      return "this_week";
    case "two_months":
      return "three_months";
    case "four_months":
    case "five_months":
    case "half_year_ago":
      return "half_year";
    default:
      return value;
  }
}

function BossActiveThresholdScale({
  value,
  onChange,
}: {
  value: PlatformFilterConfig["boss"]["active_threshold"];
  onChange: (value: PlatformFilterConfig["boss"]["active_threshold"]) => void;
}) {
  const normalized = normalizeBossActiveThreshold(value);
  const selectedIndex = Math.max(
    0,
    bossActiveThresholdOptions.findIndex((option) => option.value === normalized),
  );

  return (
    <div className="rounded-lg border border-[var(--of-border)] bg-[var(--of-surface)] px-4 py-4">
      <div className="mb-3 flex items-center justify-between gap-3 text-xs text-[var(--of-text-secondary)]">
        <span>更活跃</span>
        <span>更宽松</span>
      </div>
      <div className="relative px-2 pt-1">
        <div className="absolute left-6 right-6 top-[13px] h-1 rounded-full bg-[var(--of-border-strong)]" />
        <div
          className="absolute left-6 top-[13px] h-1 rounded-full bg-blue-500 transition-all"
          style={{
            width:
              bossActiveThresholdOptions.length > 1
                ? `calc((100% - 3rem) * ${selectedIndex / (bossActiveThresholdOptions.length - 1)})`
                : 0,
          }}
        />
        <div className="relative z-10 grid grid-cols-4 gap-y-3 sm:grid-cols-8">
          {bossActiveThresholdOptions.map((option, index) => {
            const selected = option.value === normalized;
            const beforeSelected = index <= selectedIndex;
            return (
              <button
                key={option.value}
                type="button"
                role="radio"
                aria-checked={selected}
                className="group flex flex-col items-center gap-2 border-0 bg-transparent p-0 text-center outline-none cursor-pointer"
                onClick={() => onChange(option.value)}
              >
                <span
                  className={[
                    "grid h-6 w-6 place-items-center rounded-full border-2 bg-[var(--of-surface)] transition",
                    selected
                      ? "border-blue-500 shadow-[0_0_0_5px_rgba(59,130,246,0.14)]"
                      : beforeSelected
                        ? "border-blue-400"
                        : "border-[var(--of-border-strong)] group-hover:border-blue-300",
                  ].join(" ")}
                >
                  <span
                    className={[
                      "h-2.5 w-2.5 rounded-full transition",
                      selected
                        ? "bg-blue-600"
                        : beforeSelected
                          ? "bg-blue-300"
                          : "bg-[var(--of-border-strong)] group-hover:bg-blue-400/60",
                    ].join(" ")}
                  />
                </span>
                <span
                  className={[
                    "px-1 text-xs font-medium leading-5 transition",
                    selected
                      ? "text-blue-600"
                      : beforeSelected
                        ? "text-[var(--of-text)]"
                        : "text-[var(--of-text-muted)] group-hover:text-[var(--of-text)]",
                  ].join(" ")}
                >
                  {option.label}
                </span>
              </button>
            );
          })}
        </div>
      </div>
      <div className="mt-3 text-xs leading-5 text-[var(--of-text-muted)]">
        当前阈值 ·{" "}
        <Text strong>
          {bossActiveThresholdOptions[selectedIndex]?.label ?? "本周内"}
        </Text>
      </div>
    </div>
  );
}

export type JobFilterTab = "basic" | "guard" | "platform";

export interface JobFilterConfigSectionProps {
  config: AppRuntimeConfig;
  activeProfileId?: string;
  initialTab?: JobFilterTab;
  navigationSeq?: number;
  llmActive: boolean;
  llmConfigured: boolean;
  onOpenLlmConfig: () => void;
  onGoRuntime: () => void;
  onNotify: (
    type: "success" | "error" | "info" | "warning",
    title: string,
    content: string,
    width?: number,
  ) => void;
  updateProfileById?: (
    profileId: string,
    mutate: (profile: JobProfile) => JobProfile,
  ) => void;
  updateJobFilter: (next: Partial<JobFilterConfig>) => void;
  updateGlobalCompanyBlacklist: (companies: string[]) => void;
  importRulePack: (raw: string) => { ok: boolean; message: string };
  updatePlatformFilter: (next: Partial<PlatformFilterConfig>) => void;
  updateRule: (index: number, next: Partial<RegexRule>) => void;
  addRule: () => void;
  addRules: (rules: RegexRule[]) => void;
  removeRule: (index: number) => void;
}

export function JobFilterConfigSection({
  config,
  activeProfileId,
  initialTab,
  navigationSeq,
  llmActive,
  llmConfigured,
  onOpenLlmConfig,
  onGoRuntime,
  onNotify,
  updateProfileById,
  updateJobFilter,
  updateGlobalCompanyBlacklist,
  importRulePack,
  updatePlatformFilter,
  updateRule,
  addRule,
  addRules,
  removeRule,
}: JobFilterConfigSectionProps) {
  const [jobFilterTab, setJobFilterTab] = useState<JobFilterTab>(
    initialTab ?? "basic",
  );
  const latestConfigRef = useRef(config);
  const activeProfileIdRef = useRef(activeProfileId);
  useLayoutEffect(() => {
    latestConfigRef.current = config;
    activeProfileIdRef.current = activeProfileId;
  });

  useEffect(() => {
    if (initialTab) {
      setJobFilterTab(initialTab);
    }
  }, [initialTab, navigationSeq]);
  const [ruleRequirement, setRuleRequirement] = useState("");
  const [generatingRules, setGeneratingRules] = useState(false);
  const [keywordRequirement, setKeywordRequirement] = useState("");
  const [parsingKeywords, setParsingKeywords] = useState(false);

  const generateJobFilterRules = async () => {
    const requirement = ruleRequirement.trim();
    if (!requirement) {
      onNotify(
        "warning",
        "请先描述岗位筛选需求",
        "输入岗位筛选需求后再生成规则。",
      );
      return;
    }
    if (!llmActive) {
      onOpenLlmConfig();
      return;
    }

    const targetProfileId = activeProfileIdRef.current;
    setGeneratingRules(true);
    try {
      const result = await invoke<CommandResult<RegexRule[]>>(
        "generate_job_filter_rules",
        { requirement },
      );
      if (!result.success || !result.data) {
        throw new Error(commandErrorMessage(result.error, "生成高级规则失败"));
      }
      const generated = result.data;
      if (targetProfileId && updateProfileById) {
        updateProfileById(targetProfileId, (profile) => ({
          ...profile,
          job_filter_config: {
            ...profile.job_filter_config,
            regex_rules: [...profile.job_filter_config.regex_rules, ...generated],
          },
        }));
      } else if (!targetProfileId || targetProfileId === activeProfileIdRef.current) {
        addRules(generated);
      } else {
        return;
      }
      setRuleRequirement("");
      onNotify(
        "success",
        "规则已生成",
        `已生成 ${generated.length} 条规则，请检查后保存。`,
      );
    } catch (error) {
      onNotify(
        "error",
        "生成高级规则失败",
        error instanceof Error ? error.message : "生成高级规则失败",
      );
    } finally {
      setGeneratingRules(false);
    }
  };

  const parseJobKeywordFilters = async () => {
    const requirement = keywordRequirement.trim();
    if (!requirement) {
      onNotify("warning", "请先描述关键词需求", "输入需求后再提取筛选关键词。");
      return;
    }
    if (!llmActive) {
      onOpenLlmConfig();
      return;
    }

    const targetProfileId = activeProfileIdRef.current;
    setParsingKeywords(true);
    try {
      const result = await invoke<CommandResult<ParsedKeywordFilters>>(
        "parse_job_keyword_filters",
        { requirement },
      );
      if (!result.success || !result.data) {
        throw new Error(commandErrorMessage(result.error, "提取筛选关键词失败"));
      }
      const parsed = result.data;
      if (targetProfileId && updateProfileById) {
        updateProfileById(targetProfileId, (profile) => ({
          ...profile,
          job_filter_config: {
            ...profile.job_filter_config,
            keywords: mergeUniqueKeywords(
              profile.job_filter_config.keywords,
              parsed.keywords,
            ),
            exclude_keywords: mergeUniqueKeywords(
              profile.job_filter_config.exclude_keywords,
              parsed.exclude_keywords,
            ),
            company_keywords: mergeUniqueKeywords(
              profile.job_filter_config.company_keywords,
              parsed.company_keywords,
            ),
            company_exclude_keywords: mergeUniqueKeywords(
              profile.job_filter_config.company_exclude_keywords,
              parsed.company_exclude_keywords,
            ),
          },
        }));
      } else if (!targetProfileId || targetProfileId === activeProfileIdRef.current) {
        const current = latestConfigRef.current.job_filter_config;
        updateJobFilter({
          keywords: mergeUniqueKeywords(current.keywords, parsed.keywords),
          exclude_keywords: mergeUniqueKeywords(
            current.exclude_keywords,
            parsed.exclude_keywords,
          ),
          company_keywords: mergeUniqueKeywords(
            current.company_keywords,
            parsed.company_keywords,
          ),
          company_exclude_keywords: mergeUniqueKeywords(
            current.company_exclude_keywords,
            parsed.company_exclude_keywords,
          ),
        });
      } else {
        return;
      }
      setKeywordRequirement("");
      onNotify(
        "success",
        "关键词已合并",
        "新提取的筛选词已去重合并到现有列表中。",
      );
    } catch (error) {
      onNotify(
        "error",
        "提取筛选关键词失败",
        error instanceof Error ? error.message : "提取筛选关键词失败",
      );
    } finally {
      setParsingKeywords(false);
    }
  };

  const regexRules = config.job_filter_config.regex_rules;

  return (
    <Space orientation="vertical" size="large" className="w-full">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <Title
          level={4}
          className="text-slate-900! m-0! flex items-center gap-2"
        >
          <ProductOutlined className="text-sky-500" />
          岗位筛选
        </Title>
        <Segmented<"basic" | "guard" | "platform">
          value={jobFilterTab}
          onChange={setJobFilterTab}
          options={[
            { value: "basic", label: "基础与关键词" },
            { value: "guard", label: "反噪与薪资" },
            { value: "platform", label: "平台专属与 AI" },
          ]}
        />
      </div>
      <Divider className="!my-0 opacity-10" />

      <div className={jobFilterTab === "basic" ? undefined : "hidden"}>
        <Row gutter={[24, 16]}>
          <Col xs={24} md={12}>
            <Form.Item
              label="目标岗位"
              name={["job_filter_config", "query"]}
            >
              <Input
                placeholder="前端开发、React、全栈工程师"
                title="支持逗号或顿号分隔多个岗位词，自动依次轮询搜索"
                onChange={(e) =>
                  updateJobFilter({ query: e.target.value || null })
                }
              />
            </Form.Item>
          </Col>
          <Col xs={24}>
            <Form.Item label="AI 提取关键词">
              <Space.Compact block>
                <Input
                  value={keywordRequirement}
                  placeholder="例如：岗位要 Java、Golang、数据分析，公司排除外包和保险公司"
                  onChange={(event) =>
                    setKeywordRequirement(event.target.value)
                  }
                />
                <Button
                  type="primary"
                  icon={<RobotOutlined />}
                  loading={parsingKeywords}
                  disabled={!llmActive}
                  onClick={() => void parseJobKeywordFilters()}
                >
                  提取
                </Button>
              </Space.Compact>
            </Form.Item>
          </Col>
          <Col xs={24} md={12}>
            <Form.Item label="目标城市">
              <Cascader
                multiple
                options={cityTreeOptions}
                placeholder="默认全国"
                showSearch
                expandTrigger="hover"
                maxTagCount="responsive"
                showCheckedStrategy={Cascader.SHOW_CHILD}
                value={findCityPaths(
                  getEffectiveCities(config.job_filter_config),
                )}
                onChange={(values) => {
                  const prevCities = getEffectiveCities(
                    config.job_filter_config,
                  );
                  const nextCities = normalizeCityCascaderChange(
                    values as Array<Array<string | number>>,
                    prevCities,
                  );
                  updateJobFilter({
                    cities: nextCities,
                    city: nextCities[0] ?? null,
                  });
                }}
              />
            </Form.Item>
          </Col>
          <Col xs={24} md={12}>
            <Form.Item
              label="求职类型"
              name={["job_filter_config", "job_type"]}
            >
              <Select
                options={jobTypeOptions.map((o) => ({
                  value: o.code,
                  label: o.name,
                }))}
                onChange={(v) => updateJobFilter({ job_type: v })}
              />
            </Form.Item>
          </Col>
          <Col xs={24} md={12}>
            <Form.Item
              label="薪资范围"
              name={["job_filter_config", "salary"]}
            >
              <Select
                options={salaryOptions.map((o) => ({
                  value: o.code,
                  label: o.name,
                }))}
                onChange={(v) => updateJobFilter({ salary: v })}
              />
            </Form.Item>
          </Col>
          <Col xs={24} md={12}>
            <Form.Item
              label="工作经验"
              name={["job_filter_config", "experience"]}
            >
              <Select
                mode="multiple"
                placeholder="选择经验要求"
                options={experienceOptions.map((o) => ({
                  value: o.code,
                  label: o.name,
                }))}
                onChange={(v) => updateJobFilter({ experience: v })}
              />
            </Form.Item>
          </Col>
          <Col xs={24} md={12}>
            <Form.Item label="最低学历" name={["job_filter_config", "dgree"]}>
              <Select
                mode="multiple"
                placeholder="选择学历"
                options={degreeOptions.map((o) => ({
                  value: o.code,
                  label: o.name,
                }))}
                onChange={(v) => updateJobFilter({ dgree: v })}
              />
            </Form.Item>
          </Col>
          <Col xs={24} md={12}>
            <Form.Item label="融资阶段" name={["job_filter_config", "stage"]}>
              <Select
                mode="multiple"
                placeholder="选择融资阶段"
                options={stageOptions.map((o) => ({
                  value: o.code,
                  label: o.name,
                }))}
                onChange={(v) =>
                  updateJobFilter({
                    stage: normalizeMultiSelectCodes(v),
                  })
                }
              />
            </Form.Item>
          </Col>
          <Col xs={24} md={12}>
            <Form.Item label="企业规模" name={["job_filter_config", "scale"]}>
              <Select
                mode="multiple"
                placeholder="选择企业规模"
                options={scaleOptions.map((o) => ({
                  value: o.code,
                  label: o.name,
                }))}
                onChange={(v) =>
                  updateJobFilter({
                    scale: normalizeMultiSelectCodes(v),
                  })
                }
              />
            </Form.Item>
          </Col>
          <Col xs={24}>
            <Form.Item
              label="期望行业"
              name={["job_filter_config", "industry"]}
            >
              <Cascader
                multiple
                options={industryTreeOptions}
                placeholder="搜索并选择行业"
                showSearch
                expandTrigger="hover"
                maxTagCount="responsive"
                onChange={(v: (number | undefined)[][]) => {
                  const codes = v.map(
                    (path) => path[path.length - 1] as number,
                  );
                  updateJobFilter({ industry: codes });
                }}
              />
            </Form.Item>
          </Col>
          <Col xs={24} md={12}>
            <Form.Item
              label="包含关键词"
              name={["job_filter_config", "keywords"]}
            >
              <Select
                mode="tags"
                placeholder="输入并回车添加包含词"
                onChange={(v) => updateJobFilter({ keywords: v })}
              />
            </Form.Item>
          </Col>
          <Col xs={24} md={12}>
            <Form.Item
              label="排除关键词"
              name={["job_filter_config", "exclude_keywords"]}
            >
              <Select
                mode="tags"
                placeholder="输入并回车添加排除词"
                onChange={(v) => updateJobFilter({ exclude_keywords: v })}
              />
            </Form.Item>
          </Col>
          <Col xs={24} md={12}>
            <Form.Item
              label="包含公司关键词"
              name={["job_filter_config", "company_keywords"]}
            >
              <Select
                mode="tags"
                placeholder="输入并回车添加公司包含词"
                onChange={(v) => updateJobFilter({ company_keywords: v })}
              />
            </Form.Item>
          </Col>
          <Col xs={24} md={12}>
            <Form.Item
              label="排除公司关键词"
              name={["job_filter_config", "company_exclude_keywords"]}
            >
              <Select
                mode="tags"
                placeholder="输入并回车添加公司排除词"
                onChange={(v) =>
                  updateJobFilter({ company_exclude_keywords: v })
                }
              />
            </Form.Item>
          </Col>
          <Col xs={24}>
            <GlobalBlacklistSection
              config={config}
              updateGlobalCompanyBlacklist={updateGlobalCompanyBlacklist}
              importRulePack={importRulePack}
            />
          </Col>
        </Row>
      </div>

      <div className={jobFilterTab === "guard" ? "space-y-4" : "hidden"}>
        <SettingGroup>
          <SettingToggle
            title="排除外包与派遣岗位"
            checked={Boolean(config.job_filter_config.exclude_outsourcing_jobs)}
            onChange={(checked) =>
              updateJobFilter({ exclude_outsourcing_jobs: checked })
            }
          >
            {Boolean(config.job_filter_config.exclude_outsourcing_jobs) && (
              <Form.Item label="补充外包识别词" className="mb-0!">
                <Select
                  mode="tags"
                  aria-label="补充外包识别词"
                  placeholder="输入补充词，回车添加"
                  value={config.job_filter_config.outsourcing_keywords ?? []}
                  onChange={(values: string[]) =>
                    updateJobFilter({
                      outsourcing_keywords: mergeUniqueKeywords([], values),
                    })
                  }
                />
              </Form.Item>
            )}
          </SettingToggle>
        </SettingGroup>

        <div
          className="rounded-xl border border-slate-200/80 bg-slate-50/70 px-4 py-4"
          title="增量去重追加到排除词，不覆盖已填内容"
        >
          <div className="flex items-center gap-1.5 text-sm font-semibold text-slate-700">
            <StopOutlined className="text-rose-500" />
            <span>黑名单预设</span>
          </div>
          <div className="mt-3 flex flex-wrap gap-2">
            {BLACKLIST_PRESETS.map((preset) => (
              <Button
                key={preset.id}
                size="small"
                title={preset.description}
                onClick={() => {
                  const existing = config.job_filter_config[preset.target] ?? [];
                  const merged = mergeUniqueKeywords(existing, preset.keywords);
                  const added = merged.length - existing.length;
                  updateJobFilter({ [preset.target]: merged });
                  onNotify(
                    "success",
                    `已应用「${preset.label}」`,
                    added > 0
                      ? `新增 ${added} 个过滤词，可在「基础与关键词」中微调或删除。`
                      : "该预设词已全部存在于黑名单中。",
                  );
                }}
              >
                + {preset.label}
              </Button>
            ))}
          </div>
        </div>

        <Card size="small" className="border-emerald-500/25! bg-emerald-500/5!">
          <div className="mb-3 flex items-center gap-2">
            <DollarOutlined className="text-emerald-600" />
            <Text strong>薪资与公司限制</Text>
          </div>
          <Row gutter={[16, 12]}>
            <Col xs={24} md={6}>
              <Form.Item label="最低月薪" className="mb-0!">
                <NumberField
                  min={0}
                  max={300}
                  precision={0}
                  fallback={0}
                  suffix="K"
                  title="按薪资上限比对，0 表示不限"
                  value={config.job_filter_config.min_salary_k ?? 0}
                  style={{ width: "100%" }}
                  onChange={(value) =>
                    updateJobFilter({
                      min_salary_k: value > 0 ? value : null,
                    })
                  }
                />
              </Form.Item>
            </Col>
            <Col xs={24} md={6}>
              <Form.Item label="薪资跨度上限" className="mb-0!">
                <Select
                  title="过滤过宽的薪资区间，如 10-30K 跨度为 3 倍"
                  value={config.job_filter_config.max_salary_span_ratio ?? 0}
                  options={[
                    { value: 0, label: "不限制" },
                    { value: 1.8, label: "严格 · ≤ 1.8 倍" },
                    { value: 2.0, label: "标准 · ≤ 2.0 倍" },
                    { value: 2.5, label: "宽松 · ≤ 2.5 倍" },
                    { value: 3.0, label: "仅拦极端 · ≤ 3.0 倍" },
                  ]}
                  onChange={(value) =>
                    updateJobFilter({
                      max_salary_span_ratio: value > 0 ? value : null,
                    })
                  }
                />
              </Form.Item>
            </Col>
            <Col xs={24} md={6}>
              <Form.Item label="同公司建联上限" className="mb-0!">
                <NumberField
                  min={0}
                  max={20}
                  precision={0}
                  fallback={0}
                  title="0 表示不限制，建议 2~3 个"
                  value={config.job_filter_config.max_greets_per_company ?? 0}
                  style={{ width: "100%" }}
                  onChange={(value) =>
                    updateJobFilter({
                      max_greets_per_company: value,
                    })
                  }
                />
              </Form.Item>
            </Col>
            <Col xs={24} md={6}>
              <Form.Item label="排除薪资面议" className="mb-0!">
                <div className="pt-1">
                  <Switch
                    checked={Boolean(
                      config.job_filter_config.exclude_negotiable,
                    )}
                    onChange={(checked) =>
                      updateJobFilter({ exclude_negotiable: checked })
                    }
                  />
                </div>
              </Form.Item>
            </Col>
            <Col xs={24} md={8}>
              <Form.Item label="同公司冷却天数" className="mb-0!">
                <NumberField
                  aria-label="同公司冷却天数"
                  min={0}
                  max={365}
                  precision={0}
                  fallback={0}
                  suffix="天"
                  title="0 表示不限"
                  value={config.job_filter_config.company_cooldown_days ?? 0}
                  style={{ width: "100%" }}
                  onChange={(value) =>
                    updateJobFilter({
                      company_cooldown_days: value,
                    })
                  }
                />
              </Form.Item>
            </Col>
            <Col xs={24} md={8}>
              <Form.Item label="曾婉拒公司冷却天数" className="mb-0!">
                <NumberField
                  aria-label="曾婉拒公司冷却天数"
                  min={0}
                  max={365}
                  precision={0}
                  fallback={0}
                  suffix="天"
                  title="0 表示不限"
                  value={
                    config.job_filter_config.rejected_company_cooldown_days ?? 0
                  }
                  style={{ width: "100%" }}
                  onChange={(value) =>
                    updateJobFilter({
                      rejected_company_cooldown_days: value,
                    })
                  }
                />
              </Form.Item>
            </Col>
            <Col xs={24} md={8}>
              <Form.Item label="跨平台同岗去重" className="mb-0!">
                <div className="pt-1">
                  <Switch
                    aria-label="跨平台同岗去重"
                    checked={
                      config.job_filter_config.enable_cross_platform_dedup !==
                      false
                    }
                    onChange={(checked) =>
                      updateJobFilter({
                        enable_cross_platform_dedup: checked,
                      })
                    }
                  />
                </div>
              </Form.Item>
            </Col>
          </Row>
        </Card>
      </div>

      <div className={jobFilterTab === "platform" ? "space-y-4" : "hidden"}>
        <Job51FilterSection
          value={config.platform_filter_config.job51}
          onChange={(job51) => updatePlatformFilter({ job51 })}
        />

        <Card size="small" className="mt-4 border-sky-500/25! bg-sky-500/5!">
          <div className="flex items-center justify-between gap-4">
            <Text strong>BOSS 活跃度过滤</Text>
            <Switch
              checked={config.platform_filter_config.boss.active_filter_enabled}
              onChange={(checked) =>
                updatePlatformFilter({
                  boss: {
                    ...config.platform_filter_config.boss,
                    active_filter_enabled: checked,
                  },
                })
              }
            />
          </div>
          {config.platform_filter_config.boss.active_filter_enabled && (
            <Row gutter={[16, 12]} className="mt-4">
              <Col xs={24}>
                <Form.Item label="最低活跃要求" className="mb-0!">
                  <BossActiveThresholdScale
                    value={config.platform_filter_config.boss.active_threshold}
                    onChange={(active_threshold) =>
                      updatePlatformFilter({
                        boss: {
                          ...config.platform_filter_config.boss,
                          active_threshold,
                        },
                      })
                    }
                  />
                </Form.Item>
              </Col>
            </Row>
          )}
        </Card>

        <Card size="small" className="mt-4 border-amber-500/25! bg-amber-500/5!">
          <div className="flex items-center justify-between gap-4">
            <Text strong>BOSS 猎头岗位过滤</Text>
            <Switch
              checked={
                config.platform_filter_config.boss.exclude_headhunter_jobs
              }
              onChange={(checked) =>
                updatePlatformFilter({
                  boss: {
                    ...config.platform_filter_config.boss,
                    exclude_headhunter_jobs: checked,
                  },
                })
              }
            />
          </div>
        </Card>

        <Card
          size="small"
          className="mt-4 border-indigo-500/25! bg-indigo-500/5!"
          title="猎聘专属筛选"
        >
          <div className="flex items-center justify-between gap-4">
            <Text strong>招聘者活跃度</Text>
            <Switch
              aria-label="猎聘招聘者活跃度"
              checked={Boolean(
                config.platform_filter_config.liepin.active_filter_enabled,
              )}
              onChange={(checked) =>
                updatePlatformFilter({
                  liepin: {
                    ...config.platform_filter_config.liepin,
                    active_filter_enabled: checked,
                    active_threshold:
                      config.platform_filter_config.liepin.active_threshold ??
                      "this_week",
                  },
                })
              }
            />
          </div>
          {config.platform_filter_config.liepin.active_filter_enabled && (
            <Row gutter={[16, 12]} className="mt-4">
              <Col xs={24}>
                <Form.Item label="最低活跃要求" className="mb-0!">
                  <BossActiveThresholdScale
                    value={
                      config.platform_filter_config.liepin.active_threshold ??
                      "this_week"
                    }
                    onChange={(active_threshold) =>
                      updatePlatformFilter({
                        liepin: {
                          ...config.platform_filter_config.liepin,
                          active_threshold,
                        },
                      })
                    }
                  />
                </Form.Item>
              </Col>
            </Row>
          )}
          <Divider className="!my-3 opacity-10" />
          <div className="flex items-center justify-between gap-4">
            <Text strong>过滤猎头岗位</Text>
            <Switch
              aria-label="猎聘过滤猎头岗位"
              checked={Boolean(
                config.platform_filter_config.liepin.exclude_headhunter_jobs,
              )}
              onChange={(checked) =>
                updatePlatformFilter({
                  liepin: {
                    ...config.platform_filter_config.liepin,
                    exclude_headhunter_jobs: checked,
                  },
                })
              }
            />
          </div>
        </Card>

        <Card
          size="small"
          className="mt-4 border-violet-500/25! bg-violet-500/5!"
        >
          <div className="flex items-center justify-between gap-4">
            <Text strong>AI 岗位意图复核</Text>
            <Switch
              checked={config.job_filter_config.enable_semantic_filter}
              onChange={(checked) =>
                updateJobFilter({ enable_semantic_filter: checked })
              }
            />
          </div>
          {config.job_filter_config.enable_semantic_filter && (
            <div className="mt-4 space-y-4">
              <Form.Item label="AI 语义通过分" className="mb-0!">
                <div className="flex items-center gap-4">
                  <Slider
                    className="my-0! min-w-0 flex-1"
                    min={MIN_SEMANTIC_MATCH_THRESHOLD}
                    max={MAX_SEMANTIC_MATCH_THRESHOLD}
                    ariaLabelForHandle="AI 语义通过分"
                    value={
                      config.job_filter_config.semantic_match_threshold ??
                      DEFAULT_SEMANTIC_MATCH_THRESHOLD
                    }
                    onChange={(value) =>
                      updateJobFilter({ semantic_match_threshold: value })
                    }
                  />
                  <NumberField
                    aria-label="AI 语义通过分"
                    size="small"
                    min={MIN_SEMANTIC_MATCH_THRESHOLD}
                    max={MAX_SEMANTIC_MATCH_THRESHOLD}
                    precision={0}
                    fallback={DEFAULT_SEMANTIC_MATCH_THRESHOLD}
                    suffix="分"
                    style={{ width: 92 }}
                    value={
                      config.job_filter_config.semantic_match_threshold ??
                      DEFAULT_SEMANTIC_MATCH_THRESHOLD
                    }
                    onChange={(value) =>
                      updateJobFilter({ semantic_match_threshold: value })
                    }
                  />
                </div>
              </Form.Item>
              <Form.Item
                className="mb-0!"
                label="目标岗位要求"
                name={["job_filter_config", "semantic_filter_intent"]}
                extra={
                  !llmActive
                    ? llmConfigured
                      ? "模型当前已停用"
                      : "尚未配置模型"
                    : undefined
                }
              >
                <Input.TextArea
                  autoSize={{ minRows: 3, maxRows: 6 }}
                  placeholder="例如：只投 AI 应用开发、Agent 工程师，以编码和系统落地为主；不投产品经理、销售、运营、纯算法研究岗位"
                  onChange={(event) =>
                    updateJobFilter({
                      semantic_filter_intent: event.target.value || null,
                    })
                  }
                />
              </Form.Item>
            </div>
          )}
        </Card>

        <Collapse
          ghost
          className="mt-4"
          items={[
            {
              key: "rules",
              label: (
                <div className="group flex w-full cursor-pointer items-center gap-2 text-slate-500 transition-colors hover:text-sky-600">
                  <ControlOutlined className="shrink-0 text-xs" />
                  <span className="text-xs font-bold uppercase tracking-widest whitespace-nowrap shrink-0">
                    自定义筛选规则 · {regexRules.length}
                  </span>
                  <Divider className="!m-0 flex-1 opacity-10 min-w-[40px]" />
                </div>
              ),
              children: (
                <div className="space-y-6 pt-4">
                  <Card
                    size="small"
                    className="border-sky-500/25! bg-sky-500/5!"
                  >
                    <div className="flex flex-col gap-3">
                      <Text strong className="text-slate-800">
                        <RobotOutlined className="mr-2 text-sky-600" />
                        AI 生成筛选规则
                      </Text>
                      <div className="mb-3">
                        <Input.TextArea
                          value={ruleRequirement}
                          onChange={(event) =>
                            setRuleRequirement(event.target.value)
                          }
                          placeholder="例如：只看 Java 或 Golang 后端岗位，排除外包、驻场和保险公司"
                          autoSize={{ minRows: 2, maxRows: 5 }}
                          maxLength={1000}
                          showCount
                        />
                      </div>
                      <div className="flex justify-end">
                        <Button
                          type="primary"
                          icon={<RobotOutlined />}
                          loading={generatingRules}
                          onClick={() => void generateJobFilterRules()}
                        >
                          {llmActive
                            ? "生成规则"
                            : llmConfigured
                              ? "先启用模型"
                              : "先配置模型"}
                        </Button>
                      </div>
                    </div>
                  </Card>

                  <div className="flex items-center justify-between">
                    <Text className="text-slate-500 text-xs font-semibold">
                      匹配规则 · {regexRules.length}
                    </Text>
                    <Button
                      type="text"
                      size="small"
                      icon={<PlusOutlined />}
                      onClick={(e) => {
                        e.stopPropagation();
                        addRule();
                      }}
                      className="rounded-lg! text-sky-500! hover:bg-[var(--of-accent-soft)]! font-bold"
                    >
                      新增规则
                    </Button>
                  </div>

                  <div className="space-y-3">
                    {regexRules.map((rule, index) => (
                      <Card
                        key={index}
                        size="small"
                        className="bg-[var(--of-surface)]! hover:bg-[var(--of-surface-hover)]! transition-colors border-[var(--of-border)]! relative group/card"
                      >
                        <div className="flex flex-wrap gap-3 items-end pr-10">
                          <div className="flex-1 min-w-[120px]">
                            <Text className="text-[10px] text-slate-500 font-bold block mb-1">
                              规则名称
                            </Text>
                            <Input
                              size="small"
                              value={rule.name}
                              onChange={(e) =>
                                updateRule(index, { name: e.target.value })
                              }
                              className="!bg-transparent"
                            />
                          </div>
                          <div className="flex-[2] min-w-[180px]">
                            <Text className="text-[10px] text-slate-500 font-bold block mb-1">
                              匹配表达式
                            </Text>
                            <Input
                              size="small"
                              value={rule.pattern}
                              placeholder="关键词或匹配表达式"
                              title="支持正则表达式语法"
                              onChange={(e) =>
                                updateRule(index, { pattern: e.target.value })
                              }
                              className="font-mono !bg-transparent"
                            />
                          </div>
                          <div className="flex-1 min-w-[100px]">
                            <Text className="text-[10px] text-slate-500 font-bold block mb-1">
                              匹配目标
                            </Text>
                            <Select
                              size="small"
                              value={rule.target}
                              onChange={(v) =>
                                updateRule(index, { target: v as MatchTarget })
                              }
                              className="w-full"
                              options={[
                                { value: "Title", label: "标题" },
                                { value: "Company", label: "公司" },
                                { value: "Description", label: "描述" },
                                { value: "All", label: "全部" },
                              ]}
                            />
                          </div>
                          <div className="flex-1 min-w-[80px]">
                            <Text className="text-[10px] text-slate-500 font-bold block mb-1">
                              逻辑
                            </Text>
                            <Select
                              size="small"
                              value={rule.mode}
                              onChange={(v) =>
                                updateRule(index, { mode: v as RuleMode })
                              }
                              className="w-full"
                              options={[
                                { value: "ACCEPT", label: "接受" },
                                { value: "REJECT", label: "拒绝" },
                              ]}
                            />
                          </div>
                        </div>
                        <Button
                          type="text"
                          danger
                          size="small"
                          icon={<DeleteOutlined />}
                          className="absolute top-2 right-2 opacity-0 group-hover/card:opacity-100 transition-opacity"
                          onClick={() => removeRule(index)}
                        />
                      </Card>
                    ))}
                    {regexRules.length === 0 && (
                      <div className="py-12 rounded-2xl border border-dashed border-slate-300 bg-slate-50 flex items-center justify-center">
                        <Empty
                          image={Empty.PRESENTED_IMAGE_SIMPLE}
                          description={
                            <Text className="text-slate-400 font-bold uppercase tracking-widest text-[10px]">
                              未配置筛选规则
                            </Text>
                          }
                        />
                      </div>
                    )}
                  </div>
                </div>
              ),
            },
          ]}
        />
      </div>

      <Alert
        type="info"
        showIcon
        title="投递频率、每日上限与拟人化节奏位于「运行与防封」"
        action={
          <Button size="small" type="link" onClick={onGoRuntime}>
            前往调整
          </Button>
        }
      />
    </Space>
  );
}
