import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import {
  Alert,
  Button,
  Card,
  Cascader,
  Collapse,
  Image,
  Input,
  Segmented,
  Space,
  Steps,
  Tag,
  Typography,
} from "antd";
import {
  CheckCircleOutlined,
  FilePdfOutlined,
  LoadingOutlined,
  ThunderboltOutlined,
} from "@ant-design/icons";
import { IconFilterSlash, IconShieldCheck, OfferFlowLogo } from "@/components/icons";
import {
  getDefaultJobProfile,
  getEffectiveCities,
  getJobProfiles,
  isLlmServiceUsable,
  type AppRuntimeConfig,
  type GreetConfig,
  type GreetResource,
  type JobFilterConfig,
  type ReplayConfig,
  type ResumeConfig,
} from "@/types/app-config";
import type { ResumeBootstrapSuggestion } from "@/types/audit";
import type { BrowserEnvStatus, EnvCheckResult, RpaPlatform } from "@/types/rpa";
import type { CommandResult } from "@/types/command";
import { BLACKLIST_PRESETS, mergeUniqueKeywords } from "@/lib/blacklist-presets";
import {
  cityTreeOptions,
  findCityPaths,
  normalizeCityCascaderChange,
} from "@/lib/constants";
import { setLlmApiKey } from "@/lib/llmConfig";
import {
  buildSafetyPresetPatch,
  detectSafetyPreset,
  SAFETY_PRESETS,
  type SafetyPresetId,
} from "@/lib/safety-presets";
import { NumberField } from "@/components/NumberField";
import { isValidLlmConfig, LlmConfigPanel } from "@/view/config/LlmConfigPanel";

const DEFAULT_NON_AI_GREETING =
  "您好，看到贵司的岗位与我的背景非常契合，期待有机会进一步沟通！";

function disableLlmOnGreet(greet?: GreetConfig): GreetConfig {
  const base: GreetConfig = greet ?? {
    enable_llm: false,
    reply_prompt: null,
    default_template: [],
  };
  const template = (base.default_template ?? []).map((item) =>
    item.resource_type === "LLM" ? { ...item, enabled: false } : item,
  );
  const hasEnabledText = template.some(
    (item) =>
      item.resource_type === "Text" &&
      item.enabled !== false &&
      item.content.trim().length > 0,
  );
  return {
    ...base,
    enable_llm: false,
    default_template: hasEnabledText
      ? template
      : [
          ...template,
          {
            resource_type: "Text",
            content: DEFAULT_NON_AI_GREETING,
            enabled: true,
          },
        ],
  };
}

function disableLlmOnReplay(replay?: ReplayConfig): ReplayConfig {
  return {
    ...(replay ?? ({} as ReplayConfig)),
    enable_llm: false,
  };
}

const ONBOARDING_PLATFORMS: Array<{
  value: RpaPlatform;
  label: string;
  shortLabel: string;
  appName: string;
}> = [
  { value: "boss", label: "BOSS 直聘", shortLabel: "BOSS", appName: "BOSS 直聘" },
  { value: "liepin", label: "猎聘", shortLabel: "猎聘", appName: "猎聘" },
  { value: "51job", label: "前程无忧", shortLabel: "前程无忧", appName: "前程无忧" },
];

function applyGreetingText(
  existing: GreetResource[] | undefined,
  text: string,
): GreetResource[] {
  const list = existing ?? [];
  const textIdx = list.findIndex((item) => item.resource_type === "Text");
  if (textIdx >= 0) {
    return list.map((item, idx) =>
      idx === textIdx ? { ...item, content: text, enabled: true } : item,
    );
  }
  return [...list, { resource_type: "Text", content: text, enabled: true }];
}

function applyProfilePatch(
  draft: AppRuntimeConfig,
  patch: {
    jobFilter?: Partial<JobFilterConfig>;
    resume?: Partial<ResumeConfig>;
    greet?: Partial<GreetConfig>;
  },
): AppRuntimeConfig {
  const nextTopFilter: JobFilterConfig | undefined = draft.job_filter_config
    ? { ...draft.job_filter_config, ...(patch.jobFilter ?? {}) }
    : undefined;
  const nextTopResume: ResumeConfig | undefined = draft.resume_config
    ? { ...draft.resume_config, ...(patch.resume ?? {}) }
    : undefined;
  const nextTopGreet: GreetConfig | undefined = draft.greet_config
    ? { ...draft.greet_config, ...(patch.greet ?? {}) }
    : undefined;

  if (!draft.job_profiles?.length) {
    return {
      ...draft,
      ...(nextTopFilter ? { job_filter_config: nextTopFilter } : {}),
      ...(nextTopResume ? { resume_config: nextTopResume } : {}),
      ...(nextTopGreet ? { greet_config: nextTopGreet } : {}),
    };
  }

  const defaultId = getDefaultJobProfile(draft).id;
  const nextProfiles = getJobProfiles(draft).map((profile) =>
    profile.id === defaultId
      ? {
          ...profile,
          job_filter_config: { ...profile.job_filter_config, ...(patch.jobFilter ?? {}) },
          resume_config: { ...profile.resume_config, ...(patch.resume ?? {}) },
          greet_config: { ...profile.greet_config, ...(patch.greet ?? {}) },
        }
      : profile,
  );
  return {
    ...draft,
    ...(nextTopFilter ? { job_filter_config: nextTopFilter } : {}),
    ...(nextTopResume ? { resume_config: nextTopResume } : {}),
    ...(nextTopGreet ? { greet_config: nextTopGreet } : {}),
    job_profiles: nextProfiles,
  };
}

export function Onboarding({
  config,
  onFinish,
}: {
  config: AppRuntimeConfig;
  onFinish: (config: AppRuntimeConfig) => Promise<boolean>;
}) {
  const [step, setStep] = useState(0);
  const [draft, setDraft] = useState(config);
  const [selectedSafety, setSelectedSafety] = useState<SafetyPresetId>(() => {
    const detected = detectSafetyPreset(config);
    return detected === "custom" ? "standard" : detected;
  });
  const [selectedBlacklistIds, setSelectedBlacklistIds] = useState<string[]>([
    "outsource_companies",
    "outsource_titles",
  ]);
  const [browser, setBrowser] = useState<BrowserEnvStatus | null>(null);
  const [browserError, setBrowserError] = useState("");
  const [selectedPlatform, setSelectedPlatform] = useState<RpaPlatform>("boss");
  const [platformCheckLoading, setPlatformCheckLoading] = useState(false);
  const [envByPlatform, setEnvByPlatform] = useState<
    Partial<Record<RpaPlatform, EnvCheckResult>>
  >({});
  const [checkErrorByPlatform, setCheckErrorByPlatform] = useState<
    Partial<Record<RpaPlatform, string>>
  >({});
  const [parsingResume, setParsingResume] = useState(false);
  const [resumeError, setResumeError] = useState("");
  const [bootstrapping, setBootstrapping] = useState(false);
  const [bootstrapError, setBootstrapError] = useState("");
  const [bootstrapNotice, setBootstrapNotice] = useState("");
  const [pendingApiKey, setPendingApiKey] = useState("");
  const [finishing, setFinishing] = useState(false);
  const [finishError, setFinishError] = useState("");

  const activeFilter: Partial<JobFilterConfig> =
    (draft.job_profiles?.length ? getDefaultJobProfile(draft).job_filter_config : draft.job_filter_config) ??
    {};
  const activeResume: Partial<ResumeConfig> =
    (draft.job_profiles?.length ? getDefaultJobProfile(draft).resume_config : draft.resume_config) ??
    {};
  const activeGreet: Partial<GreetConfig> =
    (draft.job_profiles?.length ? getDefaultJobProfile(draft).greet_config : draft.greet_config) ??
    {};
  const selectedCities = getEffectiveCities({
    city: activeFilter.city ?? null,
    cities: activeFilter.cities,
  });
  const activePlatformMeta =
    ONBOARDING_PLATFORMS.find((item) => item.value === selectedPlatform) ??
    ONBOARDING_PLATFORMS[0];
  const currentPlatformEnv = envByPlatform[selectedPlatform] ?? null;
  const currentPlatformError = checkErrorByPlatform[selectedPlatform] ?? "";

  useEffect(() => {
    if (step !== 1) return;
    invoke<CommandResult<BrowserEnvStatus>>("check_browser_env")
      .then((result) => {
        if (result.success && result.data) setBrowser(result.data);
        else setBrowserError(result.error?.message ?? "浏览器检测失败");
      })
      .catch(() => setBrowserError("浏览器检测失败，可稍后在求职设置中处理"));
  }, [step]);

  const handleSelectResume = async () => {
    setResumeError("");
    const selected = await open({
      directory: false,
      multiple: false,
      filters: [{ name: "PDF 简历", extensions: ["pdf"] }],
    });
    if (typeof selected !== "string") return;

    setParsingResume(true);
    try {
      const result = await invoke<CommandResult<string>>("parse_resume_pdf", { path: selected });
      if (!result.success || result.data === null) {
        setResumeError(result.error?.message ?? "简历解析失败，可稍后在设置里重新上传");
        return;
      }
      setDraft((prev) =>
        applyProfilePatch(prev, {
          resume: {
            resume_path: selected,
            resume_content: result.data,
            inject_llm_context: true,
          },
        }),
      );
    } catch (error) {
      setResumeError(error instanceof Error ? error.message : "简历解析失败");
    } finally {
      setParsingResume(false);
    }
  };

  const handleCheckPlatformLogin = async () => {
    const target = selectedPlatform;
    const meta =
      ONBOARDING_PLATFORMS.find((item) => item.value === target) ??
      ONBOARDING_PLATFORMS[0];
    setPlatformCheckLoading(true);
    setCheckErrorByPlatform((prev) => ({ ...prev, [target]: "" }));
    try {
      const result = await invoke<CommandResult<EnvCheckResult>>("check_env", {
        platform: target,
      });
      if (!result.success || !result.data) {
        setCheckErrorByPlatform((prev) => ({
          ...prev,
          [target]: result.error?.message ?? `检查 ${meta.shortLabel} 登录状态失败`,
        }));
        return;
      }
      const envData = result.data;
      setEnvByPlatform((prev) => ({ ...prev, [target]: envData }));
    } catch (error) {
      setCheckErrorByPlatform((prev) => ({
        ...prev,
        [target]:
          error instanceof Error
            ? error.message
            : `检查 ${meta.shortLabel} 登录状态失败`,
      }));
    } finally {
      setPlatformCheckLoading(false);
    }
  };

  const persistLlmDraft = async (
    llmConfig: AppRuntimeConfig["llm_config"],
  ): Promise<boolean> =>
    onFinish({
      ...draft,
      onboarding_completed: false,
      llm_config: llmConfig,
      llm_fallbacks: (draft.llm_fallbacks ?? []).filter(isLlmServiceUsable),
    });

  const handleBootstrapStrategy = async () => {
    const resumeText = activeResume.resume_content?.trim();
    if (!resumeText || !draft.llm_config || !isValidLlmConfig(draft.llm_config)) {
      return;
    }
    setBootstrapping(true);
    setBootstrapError("");
    setBootstrapNotice("");
    try {
      if (pendingApiKey.trim()) {
        const credentialResult = await setLlmApiKey(pendingApiKey.trim());
        if (!credentialResult.success) {
          setBootstrapError(credentialResult.error?.message ?? "API Key 保存失败");
          return;
        }
        setPendingApiKey("");
      }
      const persisted = await persistLlmDraft(draft.llm_config);
      if (!persisted) {
        setBootstrapError("模型配置保存失败，请检查模型设置后重试");
        return;
      }
      const result = await invoke<CommandResult<ResumeBootstrapSuggestion>>(
        "bootstrap_profile_from_resume",
        { resumeContent: resumeText },
      );
      if (!result.success || !result.data) {
        setBootstrapError(result.error?.message ?? "生成投递策略失败");
        return;
      }
      const suggestion = result.data;
      const queries = suggestion.target_queries.map((q) => q.trim()).filter(Boolean);
      const nextFilterPatch: Partial<JobFilterConfig> = {};
      if (queries.length > 0) {
        nextFilterPatch.query = queries.join("、");
      }
      if (suggestion.include_keywords.length > 0) {
        nextFilterPatch.keywords = mergeUniqueKeywords(
          activeFilter.keywords,
          suggestion.include_keywords,
        );
      }
      if (suggestion.exclude_keywords.length > 0) {
        nextFilterPatch.exclude_keywords = mergeUniqueKeywords(
          activeFilter.exclude_keywords,
          suggestion.exclude_keywords,
        );
      }
      if (suggestion.min_salary_k != null && suggestion.min_salary_k > 0) {
        nextFilterPatch.min_salary_k = suggestion.min_salary_k;
      }
      if (suggestion.semantic_filter_intent?.trim()) {
        nextFilterPatch.enable_semantic_filter = true;
        nextFilterPatch.semantic_filter_intent =
          suggestion.semantic_filter_intent.trim();
      }
      const greetingText = suggestion.greeting_template?.trim();
      const nextGreetPatch: Partial<GreetConfig> | undefined = greetingText
        ? {
            default_template: applyGreetingText(
              activeGreet.default_template,
              greetingText,
            ),
          }
        : undefined;

      setDraft((prev) =>
        applyProfilePatch(prev, {
          jobFilter: nextFilterPatch,
          greet: nextGreetPatch,
        }),
      );
      const summaryParts = [
        queries.length > 0 ? `岗位词 ${queries.length}` : null,
        suggestion.include_keywords.length > 0
          ? `关键词 ${suggestion.include_keywords.length}`
          : null,
        suggestion.min_salary_k ? `月薪 ≥ ${suggestion.min_salary_k}K` : null,
      ].filter(Boolean);
      setBootstrapNotice(
        suggestion.summary?.trim() ||
          (summaryParts.length > 0
            ? `已填充 · ${summaryParts.join(" · ")}`
            : "已按简历填充投递策略"),
      );
    } catch (error) {
      setBootstrapError(
        error instanceof Error ? error.message : "生成投递策略失败",
      );
    } finally {
      setBootstrapping(false);
    }
  };

  const toggleBlacklistPreset = (id: string) => {
    setSelectedBlacklistIds((prev) =>
      prev.includes(id) ? prev.filter((item) => item !== id) : [...prev, id],
    );
  };

  const finish = async (options?: { skipAi?: boolean; applyPresets?: boolean }) => {
    if (finishing) return;
    setFinishing(true);
    setFinishError("");
    try {
      const llm = options?.skipAi ? null : draft.llm_config;
      if (llm && pendingApiKey.trim()) {
        const credentialResult = await setLlmApiKey(pendingApiKey.trim());
        if (!credentialResult.success) {
          setFinishError(credentialResult.error?.message ?? "API Key 保存失败");
          return;
        }
        setPendingApiKey("");
      }

      let finalDraft = draft;
      if (options?.applyPresets !== false) {
        const safetyPatch = buildSafetyPresetPatch(selectedSafety, finalDraft);
        const currentExclude = activeFilter.exclude_keywords ?? [];
        const currentCompanyExclude = activeFilter.company_exclude_keywords ?? [];
        let nextExclude = [...currentExclude];
        let nextCompanyExclude = [...currentCompanyExclude];
        for (const preset of BLACKLIST_PRESETS) {
          if (!selectedBlacklistIds.includes(preset.id)) continue;
          if (preset.target === "exclude_keywords") {
            nextExclude = mergeUniqueKeywords(nextExclude, preset.keywords);
          } else {
            nextCompanyExclude = mergeUniqueKeywords(nextCompanyExclude, preset.keywords);
          }
        }
        finalDraft = applyProfilePatch(
          {
            ...finalDraft,
            periodic_delivery_config: safetyPatch.periodic_delivery_config,
            humanize_config: safetyPatch.humanize_config,
          },
          {
            jobFilter: {
              exclude_keywords: nextExclude,
              company_exclude_keywords: nextCompanyExclude,
              max_greets_per_company: safetyPatch.max_greets_per_company,
            },
          },
        );
      }

      if (llm === null) {
        const nextTopGreet = disableLlmOnGreet(finalDraft.greet_config);
        const nextTopReplay = disableLlmOnReplay(finalDraft.replay_config);
        if (finalDraft.job_profiles?.length) {
          const defaultId = getDefaultJobProfile(finalDraft).id;
          finalDraft = {
            ...finalDraft,
            greet_config: nextTopGreet,
            replay_config: nextTopReplay,
            job_profiles: getJobProfiles(finalDraft).map((profile) =>
              profile.id === defaultId
                ? {
                    ...profile,
                    greet_config: disableLlmOnGreet(profile.greet_config),
                    replay_config: disableLlmOnReplay(profile.replay_config),
                  }
                : profile,
            ),
          };
        } else {
          finalDraft = {
            ...finalDraft,
            greet_config: nextTopGreet,
            replay_config: nextTopReplay,
          };
        }
      }

      const saved = await onFinish({
        ...finalDraft,
        onboarding_completed: true,
        llm_config: llm,
        llm_fallbacks:
          llm === null
            ? []
            : (finalDraft.llm_fallbacks ?? []).filter(isLlmServiceUsable),
      });
      if (!saved) setFinishError("配置保存失败，请检查配置后重试");
    } catch (error) {
      setFinishError(error instanceof Error ? error.message : "进入应用失败，请重试");
    } finally {
      setFinishing(false);
    }
  };

  const llmDraftIncomplete = draft.llm_config !== null && !isValidLlmConfig(draft.llm_config);
  const canBootstrapStrategy = Boolean(
    draft.llm_config !== null &&
      isValidLlmConfig(draft.llm_config) &&
      activeResume.resume_content?.trim(),
  );
  const platformQrSrc = currentPlatformEnv?.qr_code_base64
    ? `data:image/png;base64,${currentPlatformEnv.qr_code_base64}`
    : null;

  return (
    <main className="app-loading">
      <Card style={{ width: 760, maxWidth: "94vw" }}>
        <Space orientation="vertical" size={18} style={{ width: "100%" }}>
          <div style={{ display: "flex", alignItems: "center", gap: 14 }}>
            <OfferFlowLogo size={44} className="app-brand-logo" />
            <Typography.Title level={3} style={{ margin: 0, letterSpacing: "-0.02em" }}>
              欢迎使用 OfferFlow
            </Typography.Title>
          </div>

          <Steps
            size="small"
            current={step}
            items={[
              { title: "求职意向与简历" },
              { title: "浏览器与登录" },
              { title: "安全档位与 AI" },
            ]}
          />

          {step === 0 && (
            <Space orientation="vertical" size={14} style={{ width: "100%" }}>
              <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 12 }}>
                <div>
                  <Typography.Text strong style={{ display: "block", marginBottom: 6 }}>
                    目标岗位
                  </Typography.Text>
                  <Input
                    placeholder="例如：前端开发、Java 后端、产品经理"
                    value={activeFilter.query ?? ""}
                    onChange={(event) =>
                      setDraft((prev) =>
                        applyProfilePatch(prev, {
                          jobFilter: { query: event.target.value || null },
                        }),
                      )
                    }
                  />
                </div>
                <div>
                  <Typography.Text strong style={{ display: "block", marginBottom: 6 }}>
                    目标城市
                  </Typography.Text>
                  <Cascader
                    multiple
                    style={{ width: "100%" }}
                    options={cityTreeOptions}
                    placeholder="默认全国"
                    showSearch
                    expandTrigger="hover"
                    maxTagCount="responsive"
                    showCheckedStrategy={Cascader.SHOW_CHILD}
                    value={findCityPaths(selectedCities)}
                    onChange={(values) => {
                      const nextCities = normalizeCityCascaderChange(
                        values as Array<Array<string | number>>,
                        selectedCities,
                      );
                      setDraft((prev) =>
                        applyProfilePatch(prev, {
                          jobFilter: {
                            cities: nextCities,
                            city: nextCities[0] ?? null,
                          },
                        }),
                      );
                    }}
                  />
                </div>
              </div>

              <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 12 }}>
                <div>
                  <Typography.Text strong style={{ display: "block", marginBottom: 6 }}>
                    最低月薪
                  </Typography.Text>
                  <NumberField
                    min={0}
                    max={300}
                    precision={0}
                    fallback={0}
                    suffix="K"
                    style={{ width: "100%" }}
                    placeholder="0 表示不限"
                    value={activeFilter.min_salary_k ?? 0}
                    onChange={(value) =>
                      setDraft((prev) =>
                        applyProfilePatch(prev, {
                          jobFilter: { min_salary_k: value > 0 ? value : null },
                        }),
                      )
                    }
                  />
                </div>
                <div>
                  <Typography.Text strong style={{ display: "block", marginBottom: 6 }}>
                    PDF 简历
                  </Typography.Text>
                  <Space>
                    <Button
                      icon={parsingResume ? <LoadingOutlined /> : <FilePdfOutlined />}
                      loading={parsingResume}
                      onClick={() => void handleSelectResume()}
                    >
                      {activeResume.resume_content ? "重新选择 PDF" : "上传 PDF 简历"}
                    </Button>
                    {activeResume.resume_content && (
                      <Tag color="success" icon={<CheckCircleOutlined />}>
                        已解析 {activeResume.resume_content.length} 字
                      </Tag>
                    )}
                  </Space>
                </div>
              </div>
              {resumeError && <Alert type="warning" showIcon title={resumeError} />}

              <div>
                <Typography.Text strong style={{ display: "flex", alignItems: "center", gap: 6, marginBottom: 6 }}>
                  <IconFilterSlash size={15} style={{ color: "#f43f5e" }} />
                  <span>屏蔽预设</span>
                </Typography.Text>
                <Space wrap size={8}>
                  {BLACKLIST_PRESETS.map((preset) => {
                    const active = selectedBlacklistIds.includes(preset.id);
                    return (
                      <Button
                        key={preset.id}
                        size="small"
                        type={active ? "primary" : "default"}
                        ghost={active}
                        title={preset.description}
                        onClick={() => toggleBlacklistPreset(preset.id)}
                      >
                        {active ? "✓ " : "+ "}
                        {preset.label}
                      </Button>
                    );
                  })}
                </Space>
              </div>

              <div style={{ display: "flex", justifyContent: "space-between", paddingTop: 6 }}>
                <Button loading={finishing} onClick={() => void finish({ skipAi: true, applyPresets: false })}>
                  先跳过，直接进入
                </Button>
                <Button type="primary" onClick={() => setStep(1)}>
                  下一步
                </Button>
              </div>
            </Space>
          )}

          {step === 1 && (
            <Space orientation="vertical" size={14} style={{ width: "100%" }}>
              {browser ? (
                <Alert
                  type={browser.browser_found && browser.user_data_dir_ok ? "success" : "warning"}
                  showIcon
                  title={
                    browser.browser_found
                      ? `已检测到 ${browser.browser_name ?? "浏览器"}`
                      : "未自动检测到 Chrome 或 Edge"
                  }
                  description={browser.browser_path ?? "可稍后在「求职设置 · 高级设置」中手动指定路径"}
                />
              ) : browserError ? (
                <Alert type="warning" showIcon title={browserError} />
              ) : (
                <Typography.Text type="secondary">正在检测本机浏览器环境…</Typography.Text>
              )}

              <Card size="small">
                <Space orientation="vertical" size={12} style={{ width: "100%" }}>
                  <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: 12, flexWrap: "wrap" }}>
                    <Segmented<RpaPlatform>
                      size="small"
                      value={selectedPlatform}
                      onChange={setSelectedPlatform}
                      options={ONBOARDING_PLATFORMS.map((item) => ({
                        value: item.value,
                        label: item.label,
                      }))}
                    />
                    <Button
                      loading={platformCheckLoading}
                      icon={platformCheckLoading ? <LoadingOutlined /> : <CheckCircleOutlined />}
                      onClick={() => void handleCheckPlatformLogin()}
                    >
                      检查 {activePlatformMeta.shortLabel} 登录
                    </Button>
                  </div>
                  {currentPlatformError && (
                    <Alert type="warning" showIcon title={currentPlatformError} />
                  )}
                  {currentPlatformEnv && (
                    <Alert
                      type={currentPlatformEnv.status === "completed" ? "success" : "info"}
                      showIcon
                      title={currentPlatformEnv.message}
                    />
                  )}
                  {platformQrSrc && (
                    <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
                      <Image
                        src={platformQrSrc}
                        width={108}
                        height={108}
                        preview={false}
                        alt={`${activePlatformMeta.appName}登录二维码`}
                      />
                      <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                        请使用 {activePlatformMeta.appName} App 扫码确认登录
                      </Typography.Text>
                    </div>
                  )}
                </Space>
              </Card>

              <div style={{ display: "flex", justifyContent: "space-between", paddingTop: 6 }}>
                <Button onClick={() => setStep(0)}>上一步</Button>
                <Space>
                  <Button loading={finishing} onClick={() => void finish({ skipAi: true })}>
                    跳过，直接进入
                  </Button>
                  <Button type="primary" onClick={() => setStep(2)}>
                    下一步
                  </Button>
                </Space>
              </div>
            </Space>
          )}

          {step === 2 && (
            <Space orientation="vertical" size={14} style={{ width: "100%" }}>
              <div>
                <Typography.Text strong style={{ display: "flex", alignItems: "center", gap: 6, marginBottom: 8 }}>
                  <IconShieldCheck size={15} style={{ color: "var(--of-accent)" }} />
                  <span>防封档位</span>
                </Typography.Text>
                <div className="of-preset-grid">
                  {SAFETY_PRESETS.map((preset) => {
                    const selected = selectedSafety === preset.id;
                    return (
                      <button
                        key={preset.id}
                        type="button"
                        className={`of-preset-card${selected ? " is-selected" : ""}`}
                        onClick={() => setSelectedSafety(preset.id)}
                      >
                        <div className="of-preset-head">
                          <span className="of-preset-title">{preset.label}</span>
                          {preset.badge && <Tag color="blue" style={{ margin: 0 }}>{preset.badge}</Tag>}
                        </div>
                        <span className="of-preset-tagline">{preset.tagline}</span>
                        <span className="of-preset-summary">{preset.summary}</span>
                      </button>
                    );
                  })}
                </div>
              </div>

              <Collapse
                ghost
                defaultActiveKey={draft.llm_config ? ["ai"] : []}
                items={[
                  {
                    key: "ai",
                    label: (
                      <Typography.Text strong>
                        AI 模型
                      </Typography.Text>
                    ),
                    children: (
                      <LlmConfigPanel
                        config={draft.llm_config}
                        onChange={(llm_config) => setDraft((v) => ({ ...v, llm_config }))}
                        onPersist={persistLlmDraft}
                        onPendingApiKeyChange={setPendingApiKey}
                        compact
                      />
                    ),
                  },
                ]}
              />

              {canBootstrapStrategy && (
                <Card size="small">
                  <Space orientation="vertical" size={10} style={{ width: "100%" }}>
                    <div
                      style={{
                        display: "flex",
                        justifyContent: "space-between",
                        alignItems: "center",
                        gap: 12,
                        flexWrap: "wrap",
                      }}
                    >
                      <Typography.Text strong>AI 简历策略生成</Typography.Text>
                      <Button
                        type="primary"
                        size="small"
                        icon={<ThunderboltOutlined />}
                        loading={bootstrapping}
                        onClick={() => void handleBootstrapStrategy()}
                      >
                        按简历生成投递策略
                      </Button>
                    </div>
                    {bootstrapError && (
                      <Alert type="warning" showIcon title={bootstrapError} />
                    )}
                    {bootstrapNotice && (
                      <Alert type="success" showIcon title={bootstrapNotice} />
                    )}
                  </Space>
                </Card>
              )}

              <div style={{ display: "flex", justifyContent: "space-between", paddingTop: 6 }}>
                <Button onClick={() => setStep(1)}>上一步</Button>
                <Space>
                  {llmDraftIncomplete && (
                    <Button loading={finishing} onClick={() => void finish({ skipAi: true })}>
                      暂不配 AI，直接进入
                    </Button>
                  )}
                  <Button
                    type="primary"
                    loading={finishing}
                    disabled={llmDraftIncomplete}
                    onClick={() => void finish()}
                  >
                    完成并开始使用
                  </Button>
                </Space>
              </div>
            </Space>
          )}

          {finishError && <Alert type="error" showIcon title={finishError} />}
        </Space>
      </Card>
    </main>
  );
}
