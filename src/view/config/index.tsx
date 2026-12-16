import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  Alert,
  Button,
  Divider,
  Dropdown,
  Form,
  Input,
  Menu,
  Modal,
  Segmented,
  Select,
  Space,
  Tabs,
  Tag,
  Typography,
} from "antd";
import {
  CheckCircleOutlined,
  CommentOutlined,
  CopyOutlined,
  DatabaseOutlined,
  DeleteOutlined,
  DownloadOutlined,
  EditOutlined,
  FilePdfOutlined,
  GlobalOutlined,
  InboxOutlined,
  InfoCircleOutlined,
  LoadingOutlined,
  MoreOutlined,
  PlusOutlined,
  ProductOutlined,
  RobotOutlined,
  SafetyOutlined,
  SlidersOutlined,
  StarOutlined,
  ThunderboltOutlined,
  UploadOutlined,
  WarningOutlined,
} from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import {
  DEFAULT_PERIODIC_DELIVERY_CONFIG,
  getAnalysisConfig,
  getHumanizeConfig,
  getJobProfiles,
  getNotificationConfig,
  getPeriodicDeliveryConfig,
  getReplyPollingConfig,
  isLlmActive,
  isLlmConfigured,
  type AnalysisConfig,
  type AppRuntimeConfig,
  type BrowserConfig,
  type ConfigGroup,
  type GreetConfig,
  type GreetResource,
  type HumanizeConfig,
  type JobFilterConfig,
  type JobProfile,
  type NotificationConfig,
  type PeriodicDeliveryConfig,
  type PlatformFilterConfig,
  type RegexRule,
  type ReplayConfig,
  type ReplyPollingConfig,
  type ReplyResource,
  type ReplyTemplate,
  type ResumeConfig,
  type StatusKind,
} from "@/types/app-config";
import { commandErrorMessage, type CommandResult } from "@/types/command";
import type { ResumeBootstrapSuggestion } from "@/types/audit";
import { mergeUniqueKeywords } from "@/lib/blacklist-presets";
import { industryTreeOptions } from "@/lib/constants";
import { AboutPanel } from "./AboutPanel";
import { AnalysisConfigSection } from "./AnalysisConfigSection";
import { BasicSettingsView } from "./BasicSettingsView";
import { BrowserConfigSection } from "./BrowserConfigSection";
import { DataManagementPanel } from "./DataManagementPanel";
import { GreetConfigSection } from "./GreetConfigSection";
import HumanizeSection from "./HumanizeSection";
import { JobFilterConfigSection, type JobFilterTab } from "./JobFilterConfigSection";
import { LlmConfigPanel } from "./LlmConfigPanel";
import NotificationSection from "./NotificationSection";
import PeriodicDeliverySection from "./PeriodicDeliverySection";
import { ReplyConfigSection } from "./ReplyConfigSection";
import ReplyPollingSection from "./ReplyPollingSection";
import { ResumeConfigSection } from "./ResumeConfigSection";

const { Title, Text } = Typography;

export type ConfigViewMode = "basic" | "advanced";
export type { JobFilterTab };

export interface ConfigPageProps {
  config: AppRuntimeConfig;
  status: StatusKind;
  message: string;
  dirty?: boolean;
  initialGroup?: ConfigGroup;
  initialMode?: ConfigViewMode;
  initialJobFilterTab?: JobFilterTab;
  navigationSeq?: number;
  onOpenLlmConfig: () => void;
  onOpenAgentTraces?: () => void;
  updateLlm: (next: AppRuntimeConfig["llm_config"]) => void;
  persistLlm: (next: AppRuntimeConfig["llm_config"]) => Promise<boolean>;
  updateLlmEnabled: (next: AppRuntimeConfig["llm_enabled"]) => void;
  updateLlmFallbacks: (next: AppRuntimeConfig["llm_fallbacks"]) => void;
  updateLlmRetryConfig: (next: AppRuntimeConfig["llm_retry_config"]) => void;
  persistConfig: () => Promise<boolean>;
  updateJobFilter: (next: Partial<JobFilterConfig>) => void;
  updateGlobalCompanyBlacklist: (companies: string[]) => void;
  importRulePack: (raw: string) => { ok: boolean; message: string };
  updatePlatformFilter: (next: Partial<PlatformFilterConfig>) => void;
  updateGreet: (next: Partial<GreetConfig>) => void;
  updateGreetDefaultResource: (
    resourceIndex: number,
    next: Partial<GreetResource>,
  ) => void;
  addGreetDefaultResource: (
    resourceType?: GreetResource["resource_type"],
    content?: string,
  ) => void;
  moveGreetDefaultResource: (resourceIndex: number, offset: -1 | 1) => void;
  removeGreetDefaultResource: (resourceIndex: number) => void;
  updateReplay: (next: Partial<ReplayConfig>) => void;
  updateReplyTemplate: (index: number, next: Partial<ReplyTemplate>) => void;
  addReplyTemplate: () => void;
  removeReplyTemplate: (index: number) => void;
  updateReplyResource: (
    templateIndex: number,
    resourceIndex: number,
    next: Partial<ReplyResource>,
  ) => void;
  addReplyResource: (templateIndex: number) => void;
  removeReplyResource: (templateIndex: number, resourceIndex: number) => void;
  updateAnalysis: (next: Partial<AnalysisConfig>) => void;
  updatePolling: (next: Partial<ReplyPollingConfig>) => void;
  updatePeriodicDelivery: (next: Partial<PeriodicDeliveryConfig>) => void;
  updateHumanize: (next: Partial<HumanizeConfig>) => void;
  updateNotification: (next: Partial<NotificationConfig>) => void;
  updateBrowser: (next: Partial<BrowserConfig>) => void;
  updateResume: (next: Partial<ResumeConfig>) => void;
  updateRule: (index: number, next: Partial<RegexRule>) => void;
  addRule: () => void;
  addRules: (rules: RegexRule[]) => void;
  removeRule: (index: number) => void;
  importConfig: (path: string) => Promise<void>;
  exportConfig: (path: string) => Promise<void>;
  onConfigImported?: () => Promise<void>;
  activeProfileId: string;
  onSelectProfile: (id: string) => void;
  onCreateProfile: (meta: Pick<JobProfile, "name" | "description">) => void;
  onDuplicateProfile: () => void;
  onUpdateProfileMeta: (
    next: Partial<Pick<JobProfile, "name" | "description">>,
  ) => void;
  onSetDefaultProfile: () => void;
  onArchiveProfile: () => void;
  onDeleteProfile: () => void;
  updateProfileById?: (
    profileId: string,
    mutate: (profile: JobProfile) => JobProfile,
  ) => void;
}

const configGroupKeys = [
  "runtime",
  "browser",
  "llm",
  "job",
  "resume",
  "greet",
  "reply",
  "analysis",
  "data",
  "about",
] as const;
type VisibleConfigGroup = (typeof configGroupKeys)[number];

const BASIC_GROUPS: ReadonlySet<ConfigGroup> = new Set([
  "job",
  "resume",
  "greet",
  "runtime",
  "llm",
]);

function resolveBasicAnchor(group?: ConfigGroup): string | null {
  switch (group) {
    case "job":
      return "basic-section-job";
    case "resume":
    case "greet":
      return "basic-section-resume";
    case "runtime":
      return "basic-section-runtime";
    case "llm":
      return "basic-section-llm";
    default:
      return null;
  }
}

const toVisibleConfigGroup = (group?: ConfigGroup): VisibleConfigGroup =>
  configGroupKeys.includes(group as VisibleConfigGroup)
    ? (group as VisibleConfigGroup)
    : "job";

const menuItems = [
  {
    type: "group" as const,
    label: "高级设置",
    children: [
      { key: "profile", icon: <ProductOutlined />, label: "多方案与精细筛选" },
    ],
  },
  {
    type: "group" as const,
    label: "系统能力",
    children: [
      { key: "runtime", icon: <SafetyOutlined />, label: "运行、防封与通知" },
      { key: "llm", icon: <RobotOutlined />, label: "AI 模型与重试" },
      { key: "browser", icon: <GlobalOutlined />, label: "浏览器环境" },
    ],
  },
  {
    type: "group" as const,
    label: "数据与应用",
    children: [
      { key: "data", icon: <DatabaseOutlined />, label: "备份与设备共享" },
      { key: "about", icon: <InfoCircleOutlined />, label: "软件与更新" },
    ],
  },
];

const profileGroupKeys = [
  "job",
  "resume",
  "greet",
  "reply",
  "analysis",
] as const;
type ProfileGroup = (typeof profileGroupKeys)[number];
const isProfileGroup = (group: VisibleConfigGroup): group is ProfileGroup =>
  profileGroupKeys.includes(group as ProfileGroup);

const profileTabItems = [
  { key: "job", icon: <ProductOutlined />, label: "岗位筛选" },
  { key: "resume", icon: <FilePdfOutlined />, label: "简历配置" },
  { key: "greet", icon: <CommentOutlined />, label: "打招呼" },
  { key: "reply", icon: <CommentOutlined />, label: "自动回复" },
  { key: "analysis", icon: <ThunderboltOutlined />, label: "岗位分析" },
];

function AdvancedConfigForm({
  config,
  children,
}: {
  config: AppRuntimeConfig;
  children: React.ReactNode;
}) {
  const [form] = Form.useForm();

  useEffect(() => {
    const nextConfig = { ...config };
    const jobFilter = { ...nextConfig.job_filter_config };

    if (jobFilter.industry && jobFilter.industry.length > 0) {
      const industryPaths: number[][] = [];
      for (const code of jobFilter.industry) {
        let found = false;
        for (const cat of industryTreeOptions) {
          const sub = cat.children?.find((s) => s.value === code);
          if (sub) {
            industryPaths.push([cat.value, sub.value]);
            found = true;
            break;
          }
        }
        if (!found) industryPaths.push([code]);
      }
      (jobFilter as unknown as { industry: number[][] }).industry =
        industryPaths;
    }

    form.setFieldsValue({
      ...nextConfig,
      job_filter_config: jobFilter,
    });
  }, [config, form]);

  return (
    <Form
      form={form}
      layout="vertical"
      requiredMark={false}
      className="flex h-full min-w-0 flex-1 flex-col overflow-hidden"
      onSubmitCapture={(e) => {
        e.preventDefault();
      }}
    >
      {children}
    </Form>
  );
}

export function ConfigPage(props: ConfigPageProps) {
  const [viewMode, setViewMode] = useState<ConfigViewMode>(() => {
    if (props.initialMode) return props.initialMode;
    if (props.initialGroup && !BASIC_GROUPS.has(props.initialGroup))
      return "advanced";
    return "basic";
  });
  const [activeGroup, setActiveGroup] = useState<VisibleConfigGroup>(() =>
    toVisibleConfigGroup(props.initialGroup),
  );
  const [noticeModal, noticeModalContextHolder] = Modal.useModal();
  const [profileModalMode, setProfileModalMode] = useState<
    "create" | "edit" | null
  >(null);
  const [profileDraft, setProfileDraft] = useState({
    name: "",
    description: "",
  });

  const profiles = getJobProfiles(props.config);
  const activeProfile =
    profiles.find((profile) => profile.id === props.activeProfileId) ??
    profiles[0];
  const latestPropsRef = useRef(props);
  const latestProfilesRef = useRef(profiles);
  const latestActiveProfileRef = useRef(activeProfile);
  useLayoutEffect(() => {
    latestPropsRef.current = props;
    latestProfilesRef.current = profiles;
    latestActiveProfileRef.current = activeProfile;
  });
  const defaultProfileId =
    props.config.default_job_profile_id || profiles[0]?.id;
  const canArchive =
    activeProfile.id !== defaultProfileId && !activeProfile.archived;
  const canDelete =
    profiles.length > 1 && activeProfile.id !== defaultProfileId;
  const llmConfigured = isLlmConfigured(props.config);
  const llmActive = isLlmActive(props.config);
  const llmEnabled = props.config.llm_enabled !== false;

  const showNotice = (
    type: "success" | "error" | "info" | "warning",
    title: string,
    content: string,
    width = 520,
  ) => {
    noticeModal[type]({
      title,
      content,
      centered: true,
      width,
      okText: "知道了",
    });
  };

  const openProfileModal = (mode: "create" | "edit") => {
    setProfileModalMode(mode);
    setProfileDraft(
      mode === "edit"
        ? {
            name: activeProfile.name,
            description: activeProfile.description ?? "",
          }
        : { name: "", description: "" },
    );
  };

  const saveProfileMeta = () => {
    const name = profileDraft.name.trim();
    if (!name) {
      showNotice("warning", "方案名称不能为空", "请输入方案名称后再继续。");
      return;
    }
    const meta = { name, description: profileDraft.description.trim() || null };
    if (profileModalMode === "create") props.onCreateProfile(meta);
    if (profileModalMode === "edit") props.onUpdateProfileMeta(meta);
    setProfileModalMode(null);
  };

  const handleProfileAction = ({ key }: { key: string }) => {
    if (key === "edit") openProfileModal("edit");
    if (key === "duplicate") props.onDuplicateProfile();
    if (key === "default") props.onSetDefaultProfile();
    if (key === "archive") {
      noticeModal.confirm({
        title: "归档这张求职方案？",
        content:
          "归档后不会出现在新任务的方案列表中，历史任务和会话仍可继续使用。",
        okText: "确认归档",
        cancelText: "取消",
        onOk: props.onArchiveProfile,
      });
    }
    if (key === "delete") {
      noticeModal.confirm({
        title: "删除这张求职方案？",
        content: "删除后无法恢复；已入队任务仍会使用原有执行快照。",
        okText: "删除",
        cancelText: "取消",
        okButtonProps: { danger: true },
        onOk: props.onDeleteProfile,
      });
    }
  };

  useEffect(() => {
    const nextGroup = toVisibleConfigGroup(props.initialGroup);
    setActiveGroup(nextGroup);
    const nextMode: ConfigViewMode = props.initialMode
      ? props.initialMode
      : props.initialGroup && !BASIC_GROUPS.has(props.initialGroup)
        ? "advanced"
        : "basic";
    setViewMode(nextMode);
    if (nextMode === "basic") {
      const anchor = resolveBasicAnchor(props.initialGroup);
      if (anchor) {
        window.setTimeout(() => {
          document
            .getElementById(anchor)
            ?.scrollIntoView({ behavior: "smooth", block: "start" });
        }, 50);
      }
    }
  }, [props.initialGroup, props.initialMode, props.navigationSeq]);

  const selectConfigFile = async () => {
    const selected = await open({
      directory: false,
      multiple: false,
      filters: [{ name: "配置文件", extensions: ["yaml", "yml", "json"] }],
    });

    if (typeof selected === "string") {
      await props.importConfig(selected);
    }
  };

  const selectExportConfigFile = async () => {
    const selected = await save({
      defaultPath: "app_config.yaml",
      filters: [{ name: "配置文件", extensions: ["yaml", "yml"] }],
    });

    if (typeof selected === "string") {
      await props.exportConfig(selected);
    }
  };

  const selectResumePdf = async () => {
    const targetProfileId = latestActiveProfileRef.current.id;
    const selected = await open({
      directory: false,
      multiple: false,
      filters: [{ name: "PDF 简历", extensions: ["pdf"] }],
    });

    if (typeof selected !== "string") {
      return;
    }

    const loading = noticeModal.info({
      title: "正在解析 PDF 简历...",
      content: (
        <Space align="start" size={8}>
          <LoadingOutlined className="mt-1 text-sky-500" spin />
          <span>请稍候，解析完成后会自动写回配置。</span>
        </Space>
      ),
      centered: true,
      okButtonProps: { style: { display: "none" } },
      closable: false,
      mask: { closable: false },
      keyboard: false,
    });
    try {
      const result = await invoke<CommandResult<string>>("parse_resume_pdf", {
        path: selected,
      });
      if (!result.success || result.data === null) {
        throw new Error(commandErrorMessage(result.error, "简历解析失败"));
      }

      const resumePatch: Partial<ResumeConfig> = {
        resume_path: selected,
        resume_content: result.data,
      };
      const latestProps = latestPropsRef.current;
      if (latestProps.updateProfileById) {
        latestProps.updateProfileById(targetProfileId, (profile) => ({
          ...profile,
          resume_config: {
            ...profile.resume_config,
            ...resumePatch,
          },
        }));
      } else if (latestActiveProfileRef.current.id === targetProfileId) {
        latestProps.updateResume(resumePatch);
      }
      showNotice("success", "简历解析完成", "简历内容已写入配置。");
    } catch (error: unknown) {
      showNotice(
        "error",
        "简历解析失败",
        error instanceof Error ? error.message : "简历解析失败",
      );
    } finally {
      loading.destroy();
    }
  };

  const applyBootstrapSuggestion = (
    suggestion: ResumeBootstrapSuggestion,
    targetProfileId?: string,
  ) => {
    const latestProps = latestPropsRef.current;
    const latestProfiles = latestProfilesRef.current;
    const resolvedTargetId = targetProfileId ?? latestActiveProfileRef.current.id;
    const targetProfile = latestProfiles.find(
      (profile) => profile.id === resolvedTargetId,
    );
    if (!targetProfile) return;

    const suggestedName = suggestion.suggested_profile_name?.trim();
    const shouldRename = Boolean(
      suggestedName &&
        suggestedName !== targetProfile.name &&
        !latestProfiles.some(
          (profile) =>
            profile.id !== targetProfile.id &&
            profile.name.trim().toLowerCase() === suggestedName.toLowerCase(),
        ),
    );

    const queries = suggestion.target_queries
      .map((item) => item.trim())
      .filter(Boolean);
    const greetingText = suggestion.greeting_template?.trim();

    if (latestProps.updateProfileById) {
      latestProps.updateProfileById(resolvedTargetId, (profile) => {
        const nextFilterPatch: Partial<JobFilterConfig> = {};
        if (queries.length > 0) {
          nextFilterPatch.query = queries.join("、");
        }
        if (suggestion.include_keywords.length > 0) {
          nextFilterPatch.keywords = mergeUniqueKeywords(
            profile.job_filter_config.keywords,
            suggestion.include_keywords,
          );
        }
        if (suggestion.exclude_keywords.length > 0) {
          nextFilterPatch.exclude_keywords = mergeUniqueKeywords(
            profile.job_filter_config.exclude_keywords,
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

        let nextGreetConfig = profile.greet_config;
        if (greetingText) {
          const existing = profile.greet_config.default_template ?? [];
          const textIdx = existing.findIndex((item) => item.resource_type === "Text");
          const nextTemplate: GreetResource[] =
            textIdx >= 0
              ? existing.map((item, idx) =>
                  idx === textIdx
                    ? { ...item, content: greetingText, enabled: true }
                    : item,
                )
              : [
                  ...existing,
                  { resource_type: "Text", content: greetingText, enabled: true },
                ];
          nextGreetConfig = {
            ...profile.greet_config,
            default_template: nextTemplate,
          };
        }

        return {
          ...profile,
          ...(shouldRename && suggestedName ? { name: suggestedName } : {}),
          job_filter_config:
            Object.keys(nextFilterPatch).length > 0
              ? { ...profile.job_filter_config, ...nextFilterPatch }
              : profile.job_filter_config,
          greet_config: nextGreetConfig,
          resume_config: profile.resume_config.inject_llm_context
            ? profile.resume_config
            : { ...profile.resume_config, inject_llm_context: true },
        };
      });
      return;
    }

    if (latestActiveProfileRef.current.id !== resolvedTargetId) {
      return;
    }

    if (shouldRename && suggestedName) {
      latestProps.onUpdateProfileMeta({ name: suggestedName });
    }

    const nextFilterPatch: Partial<JobFilterConfig> = {};
    if (queries.length > 0) {
      nextFilterPatch.query = queries.join("、");
    }
    if (suggestion.include_keywords.length > 0) {
      nextFilterPatch.keywords = mergeUniqueKeywords(
        latestProps.config.job_filter_config.keywords,
        suggestion.include_keywords,
      );
    }
    if (suggestion.exclude_keywords.length > 0) {
      nextFilterPatch.exclude_keywords = mergeUniqueKeywords(
        latestProps.config.job_filter_config.exclude_keywords,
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
    if (Object.keys(nextFilterPatch).length > 0) {
      latestProps.updateJobFilter(nextFilterPatch);
    }

    if (greetingText) {
      const existing = latestProps.config.greet_config.default_template ?? [];
      const textIdx = existing.findIndex((item) => item.resource_type === "Text");
      const nextTemplate: GreetResource[] =
        textIdx >= 0
          ? existing.map((item, idx) =>
              idx === textIdx
                ? { ...item, content: greetingText, enabled: true }
                : item,
            )
          : [
              ...existing,
              { resource_type: "Text", content: greetingText, enabled: true },
            ];
      latestProps.updateGreet({ default_template: nextTemplate });
    }

    if (!latestProps.config.resume_config.inject_llm_context) {
      latestProps.updateResume({ inject_llm_context: true });
    }
  };

  const renderContent = () => {
    switch (activeGroup) {
      case "runtime":
        return (
          <Space orientation="vertical" size="large" className="w-full">
            <Title
              level={4}
              className="text-slate-900! m-0! flex items-center gap-2"
            >
              <SafetyOutlined className="text-sky-500" />
              运行与防封
            </Title>
            <Divider className="!my-0 opacity-10" />
            <PeriodicDeliverySection
              config={getPeriodicDeliveryConfig(props.config)}
              onChange={props.updatePeriodicDelivery}
              resetTo={DEFAULT_PERIODIC_DELIVERY_CONFIG}
              resetLabel="恢复出厂默认"
            />
            <HumanizeSection
              config={getHumanizeConfig(props.config)}
              onChange={props.updateHumanize}
            />
            <ReplyPollingSection
              config={getReplyPollingConfig(props.config)}
              onChange={props.updatePolling}
            />
            <NotificationSection
              config={getNotificationConfig(props.config)}
              onChange={props.updateNotification}
            />
          </Space>
        );
      case "llm":
        return (
          <LlmConfigPanel
            config={props.config.llm_config}
            enabled={llmEnabled}
            onChange={props.updateLlm}
            onEnabledChange={(enabled) =>
              props.updateLlmEnabled(enabled ? undefined : false)
            }
            onPersist={props.persistLlm}
            onPersistAll={props.persistConfig}
            fallbacks={props.config.llm_fallbacks}
            onFallbacksChange={props.updateLlmFallbacks}
            retryConfig={props.config.llm_retry_config}
            onRetryConfigChange={props.updateLlmRetryConfig}
            dirty={props.dirty}
          />
        );
      case "data":
        return (
          <DataManagementPanel onConfigImported={props.onConfigImported} />
        );
      case "job":
        return (
          <JobFilterConfigSection
            config={props.config}
            activeProfileId={activeProfile.id}
            initialTab={props.initialJobFilterTab}
            navigationSeq={props.navigationSeq}
            llmActive={llmActive}
            llmConfigured={llmConfigured}
            onOpenLlmConfig={props.onOpenLlmConfig}
            onGoRuntime={() => setActiveGroup("runtime")}
            onNotify={showNotice}
            updateProfileById={props.updateProfileById}
            updateJobFilter={props.updateJobFilter}
            updateGlobalCompanyBlacklist={props.updateGlobalCompanyBlacklist}
            importRulePack={props.importRulePack}
            updatePlatformFilter={props.updatePlatformFilter}
            updateRule={props.updateRule}
            addRule={props.addRule}
            addRules={props.addRules}
            removeRule={props.removeRule}
          />
        );
      case "greet":
        return (
          <GreetConfigSection
            config={props.config.greet_config}
            activeProfileId={props.activeProfileId}
            resumeContextEnabled={props.config.resume_config.inject_llm_context}
            llmActive={llmActive}
            llmConfigured={llmConfigured}
            onOpenLlmConfig={props.onOpenLlmConfig}
            onOpenAgentTraces={props.onOpenAgentTraces}
            updateGreet={props.updateGreet}
            updateGreetDefaultResource={props.updateGreetDefaultResource}
            addGreetDefaultResource={props.addGreetDefaultResource}
            moveGreetDefaultResource={props.moveGreetDefaultResource}
            removeGreetDefaultResource={props.removeGreetDefaultResource}
          />
        );
      case "analysis":
        return (
          <AnalysisConfigSection
            config={getAnalysisConfig(props.config)}
            llmActive={llmActive}
            llmConfigured={llmConfigured}
            onOpenLlmConfig={props.onOpenLlmConfig}
            onChange={props.updateAnalysis}
          />
        );
      case "reply":
        return (
          <ReplyConfigSection
            config={props.config.replay_config}
            activeProfileId={props.activeProfileId}
            resumeContextEnabled={props.config.resume_config.inject_llm_context}
            llmActive={llmActive}
            llmConfigured={llmConfigured}
            onOpenLlmConfig={props.onOpenLlmConfig}
            onOpenAgentTraces={props.onOpenAgentTraces}
            onGoRuntime={() => setActiveGroup("runtime")}
            updateReplay={props.updateReplay}
            updateReplyTemplate={props.updateReplyTemplate}
            addReplyTemplate={props.addReplyTemplate}
            removeReplyTemplate={props.removeReplyTemplate}
            updateReplyResource={props.updateReplyResource}
            addReplyResource={props.addReplyResource}
            removeReplyResource={props.removeReplyResource}
          />
        );
      case "browser":
        return (
          <BrowserConfigSection
            config={props.config.browser_config}
            onChange={props.updateBrowser}
          />
        );
      case "resume":
        return (
          <ResumeConfigSection
            config={props.config.resume_config}
            activeProfileId={activeProfile.id}
            llmActive={llmActive}
            llmConfigured={llmConfigured}
            onOpenLlmConfig={props.onOpenLlmConfig}
            onSelectResumePdf={selectResumePdf}
            onChange={props.updateResume}
            onApplyBootstrapSuggestion={applyBootstrapSuggestion}
          />
        );
      case "about":
        return <AboutPanel />;
    }
  };

  const saveStatusBadge = (
    <div className="rounded-xl border border-slate-200/80 bg-white px-3 py-1.5 text-xs text-slate-500">
      {props.status === "loading" ? (
        <>
          <LoadingOutlined className="mr-1.5 text-sky-500" />
          正在自动保存…
        </>
      ) : props.status === "error" ? (
        <>
          <WarningOutlined className="mr-1.5 text-red-500" />
          {props.message || "自动保存失败，修改后将重试"}
        </>
      ) : props.dirty ? (
        <>
          <LoadingOutlined className="mr-1.5 text-sky-500" />
          等待自动保存…
        </>
      ) : (
        <>
          <CheckCircleOutlined className="mr-1.5 text-emerald-500" />
          配置已自动保存
        </>
      )}
    </div>
  );

  return (
    <>
      {noticeModalContextHolder}
      <div className="of-config-surface flex h-full w-full flex-col gap-3 animate-in">
        <div className="flex flex-wrap items-center justify-between gap-3 rounded-2xl border border-slate-200/80 bg-white px-4 py-2.5 shadow-xs">
          <Segmented<ConfigViewMode>
            value={viewMode}
            onChange={setViewMode}
            options={[
              { value: "basic", label: "基础设置" },
              { value: "advanced", label: "高级设置" },
            ]}
          />
          <Space size={8}>
            {viewMode === "basic" && (
              <>
                <Button
                  size="small"
                  type="text"
                  icon={<DatabaseOutlined />}
                  onClick={() => {
                    setActiveGroup("data");
                    setViewMode("advanced");
                  }}
                >
                  备份
                </Button>
                <Button
                  size="small"
                  type="text"
                  icon={<InfoCircleOutlined />}
                  onClick={() => {
                    setActiveGroup("about");
                    setViewMode("advanced");
                  }}
                >
                  关于
                </Button>
              </>
            )}
            {saveStatusBadge}
          </Space>
        </div>

        {viewMode === "basic" ? (
          <div className="min-h-0 flex-1 overflow-y-auto pr-1">
            <BasicSettingsView
              config={props.config}
              dirty={props.dirty}
              onSelectResumePdf={selectResumePdf}
              updateJobFilter={props.updateJobFilter}
              updateGlobalCompanyBlacklist={props.updateGlobalCompanyBlacklist}
              importRulePack={props.importRulePack}
              updateResume={props.updateResume}
              updateGreet={props.updateGreet}
              updateGreetDefaultResource={props.updateGreetDefaultResource}
              addGreetDefaultResource={props.addGreetDefaultResource}
              updateReplay={props.updateReplay}
              updatePeriodicDelivery={props.updatePeriodicDelivery}
              updateHumanize={props.updateHumanize}
              updateNotification={props.updateNotification}
              updateLlm={props.updateLlm}
              persistLlm={props.persistLlm}
              persistConfig={props.persistConfig}
              updateLlmEnabled={props.updateLlmEnabled}
              onSwitchToAdvanced={(group) => {
                if (group) setActiveGroup(toVisibleConfigGroup(group));
                setViewMode("advanced");
              }}
            />
          </div>
        ) : (
          <div className="flex min-h-0 flex-1 flex-col gap-4 md:flex-row">
            <aside className="flex w-full flex-shrink-0 flex-col gap-3 md:w-[216px]">
              <Menu
                mode="vertical"
                selectedKeys={[
                  isProfileGroup(activeGroup) ? "profile" : activeGroup,
                ]}
                onSelect={({ key }) =>
                  setActiveGroup(
                    key === "profile"
                      ? isProfileGroup(activeGroup)
                        ? activeGroup
                        : "job"
                      : (key as VisibleConfigGroup),
                  )
                }
                items={menuItems}
                className="rounded-2xl border border-[var(--of-border)] bg-[var(--of-surface)]! p-2 shadow-xs"
              />
              <Dropdown
                menu={{
                  items: [
                    {
                      key: "import",
                      icon: <UploadOutlined />,
                      label: "导入配置模板",
                      onClick: selectConfigFile,
                    },
                    {
                      key: "export",
                      icon: <DownloadOutlined />,
                      label: "导出配置模板",
                      onClick: selectExportConfigFile,
                    },
                  ],
                }}
                trigger={["click"]}
              >
                <Button
                  disabled={props.status === "loading"}
                  className="h-10! w-full justify-start! text-slate-600!"
                >
                  配置文件 <MoreOutlined className="ml-auto" />
                </Button>
              </Dropdown>
              <Button
                type="text"
                size="small"
                icon={<SlidersOutlined />}
                onClick={() => setViewMode("basic")}
              >
                返回基础设置
              </Button>
            </aside>

            <AdvancedConfigForm config={props.config}>
              <div className="flex min-h-0 flex-1 flex-col overflow-hidden rounded-2xl border border-slate-200/80 bg-white shadow-xs">
                {isProfileGroup(activeGroup) && (
                  <div className="flex-shrink-0 border-b border-slate-200 bg-white px-5 pt-5 md:px-8 md:pt-6">
                    <div className="flex flex-col gap-4 xl:flex-row xl:items-start xl:justify-between">
                      <div className="min-w-0">
                        <Text className="mb-1 block text-[11px] font-bold uppercase tracking-[0.18em] text-sky-600">
                          当前求职方案
                        </Text>
                        <div className="flex flex-wrap items-center gap-2">
                          <Select
                            aria-label="当前求职方案"
                            size="large"
                            popupMatchSelectWidth={false}
                            className="min-w-[240px] max-w-full md:min-w-[320px]"
                            value={activeProfile.id}
                            onChange={props.onSelectProfile}
                            options={profiles.map((profile) => ({
                              value: profile.id,
                              label: `${profile.name}${profile.id === defaultProfileId ? " · 默认" : ""}${profile.archived ? " · 已归档" : ""}`,
                            }))}
                          />
                          {activeProfile.id === defaultProfileId && (
                            <Tag color="blue">默认使用</Tag>
                          )}
                          {activeProfile.archived && <Tag>已归档</Tag>}
                        </div>
                        {activeProfile.description && (
                          <Text
                            type="secondary"
                            className="mt-2 block max-w-2xl text-xs!"
                          >
                            {activeProfile.description}
                          </Text>
                        )}
                      </div>
                      <Space wrap size={8}>
                        <Button
                          type="primary"
                          icon={<PlusOutlined />}
                          onClick={() => openProfileModal("create")}
                        >
                          新建方案
                        </Button>
                        <Dropdown
                          trigger={["click"]}
                          menu={{
                            onClick: handleProfileAction,
                            items: [
                              {
                                key: "edit",
                                icon: <EditOutlined />,
                                label: "编辑名称与说明",
                              },
                              {
                                key: "duplicate",
                                icon: <CopyOutlined />,
                                label: "复制当前方案",
                              },
                              { type: "divider" },
                              {
                                key: "default",
                                icon: <StarOutlined />,
                                label:
                                  activeProfile.id === defaultProfileId
                                    ? "当前已是默认方案"
                                    : "设为默认方案",
                                disabled:
                                  activeProfile.id === defaultProfileId ||
                                  activeProfile.archived,
                              },
                              {
                                key: "archive",
                                icon: <InboxOutlined />,
                                label: "归档当前方案",
                                disabled: !canArchive,
                              },
                              {
                                key: "delete",
                                icon: <DeleteOutlined />,
                                label: "删除当前方案",
                                danger: true,
                                disabled: !canDelete,
                              },
                            ],
                          }}
                        >
                          <Button icon={<MoreOutlined />}>方案管理</Button>
                        </Dropdown>
                      </Space>
                    </div>
                    <Tabs
                      className="mt-4 [&_.ant-tabs-nav]:mb-0!"
                      activeKey={activeGroup}
                      onChange={(key) => setActiveGroup(key as ProfileGroup)}
                      items={profileTabItems}
                    />
                  </div>
                )}
                <div className="min-h-0 flex-1 overflow-x-hidden overflow-y-auto px-6 py-6 md:px-10 md:py-8">
                  {renderContent()}
                </div>
              </div>
            </AdvancedConfigForm>
          </div>
        )}

        <Modal
          title={
            profileModalMode === "create" ? "新建求职方案" : "编辑方案信息"
          }
          open={profileModalMode !== null}
          okText={profileModalMode === "create" ? "创建并切换" : "保存"}
          cancelText="取消"
          onCancel={() => setProfileModalMode(null)}
          onOk={saveProfileMeta}
          destroyOnHidden
        >
          <Space orientation="vertical" size={14} className="mt-3 w-full">
            <div className="w-full">
              <Text strong>方案名称</Text>
              <Input
                autoFocus
                className="mt-2"
                maxLength={40}
                placeholder="例如：新加坡 AI 应用工程师"
                value={profileDraft.name}
                onChange={(event) =>
                  setProfileDraft((draft) => ({
                    ...draft,
                    name: event.target.value,
                  }))
                }
                onPressEnter={saveProfileMeta}
              />
            </div>
            <div className="w-full">
              <Text strong>方案说明</Text>
              <Input.TextArea
                className="mt-2"
                autoSize={{ minRows: 3, maxRows: 5 }}
                maxLength={160}
                showCount
                placeholder="说明目标岗位、地区或使用场景"
                value={profileDraft.description}
                onChange={(event) =>
                  setProfileDraft((draft) => ({
                    ...draft,
                    description: event.target.value,
                  }))
                }
              />
            </div>
            {profileModalMode === "create" && (
              <Alert
                type="info"
                showIcon
                title="新方案将复制默认方案的当前配置，创建后可独立调整。"
              />
            )}
          </Space>
        </Modal>
      </div>
    </>
  );
}
