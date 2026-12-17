import { createContext, useContext, type ReactNode } from "react";
import type {
  AnalysisConfig,
  AppRuntimeConfig,
  BrowserConfig,
  ConfigGroup,
  GreetConfig,
  GreetResource,
  HumanizeConfig,
  JobFilterConfig,
  JobProfile,
  NotificationConfig,
  PeriodicDeliveryConfig,
  PlatformFilterConfig,
  RegexRule,
  ReplayConfig,
  ReplyPollingConfig,
  ReplyResource,
  ReplyTemplate,
  ResumeConfig,
  StatusKind,
} from "@/types/app-config";
import type { JobFilterTab } from "@/view/config/JobFilterConfigSection";

export type ConfigViewMode = "basic" | "advanced";
export type { JobFilterTab };

export interface ConfigCenterStateGroup {
  config: AppRuntimeConfig;
  status: StatusKind;
  message: string;
  dirty?: boolean;
}

export interface ConfigCenterNavigationGroup {
  initialGroup?: ConfigGroup;
  initialMode?: ConfigViewMode;
  initialJobFilterTab?: JobFilterTab;
  navigationSeq?: number;
  onOpenLlmConfig: () => void;
  onOpenAgentTraces?: () => void;
}

export interface ConfigCenterProfilesGroup {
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

export interface ConfigCenterLlmGroup {
  updateLlm: (next: AppRuntimeConfig["llm_config"]) => void;
  persistLlm: (next: AppRuntimeConfig["llm_config"]) => Promise<boolean>;
  updateLlmEnabled: (next: AppRuntimeConfig["llm_enabled"]) => void;
  updateLlmFallbacks: (next: AppRuntimeConfig["llm_fallbacks"]) => void;
  updateLlmRetryConfig: (next: AppRuntimeConfig["llm_retry_config"]) => void;
  persistConfig: () => Promise<boolean>;
}

export interface ConfigCenterFiltersGroup {
  updateJobFilter: (next: Partial<JobFilterConfig>) => void;
  updateGlobalCompanyBlacklist: (companies: string[]) => void;
  importRulePack: (raw: string) => { ok: boolean; message: string };
  updatePlatformFilter: (next: Partial<PlatformFilterConfig>) => void;
  updateRule: (index: number, next: Partial<RegexRule>) => void;
  addRule: () => void;
  addRules: (rules: RegexRule[]) => void;
  removeRule: (index: number) => void;
}

export interface ConfigCenterMessagingGroup {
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
}

export interface ConfigCenterRuntimeGroup {
  updateAnalysis: (next: Partial<AnalysisConfig>) => void;
  updatePolling: (next: Partial<ReplyPollingConfig>) => void;
  updatePeriodicDelivery: (next: Partial<PeriodicDeliveryConfig>) => void;
  updateHumanize: (next: Partial<HumanizeConfig>) => void;
  updateNotification: (next: Partial<NotificationConfig>) => void;
  updateBrowser: (next: Partial<BrowserConfig>) => void;
  updateResume: (next: Partial<ResumeConfig>) => void;
}

export interface ConfigCenterIoGroup {
  importConfig: (path: string) => Promise<void>;
  exportConfig: (path: string) => Promise<void>;
  onConfigImported?: () => Promise<void>;
}

export interface ConfigCenterContextValue {
  state: ConfigCenterStateGroup;
  navigation: ConfigCenterNavigationGroup;
  profiles: ConfigCenterProfilesGroup;
  llm: ConfigCenterLlmGroup;
  filters: ConfigCenterFiltersGroup;
  messaging: ConfigCenterMessagingGroup;
  runtime: ConfigCenterRuntimeGroup;
  io: ConfigCenterIoGroup;
}

export type FlatConfigCenterProps = ConfigCenterStateGroup &
  ConfigCenterNavigationGroup &
  ConfigCenterProfilesGroup &
  ConfigCenterLlmGroup &
  ConfigCenterFiltersGroup &
  ConfigCenterMessagingGroup &
  ConfigCenterRuntimeGroup &
  ConfigCenterIoGroup;

export const ConfigCenterContext =
  createContext<ConfigCenterContextValue | null>(null);

export function ConfigCenterProvider({
  value,
  children,
}: {
  value: ConfigCenterContextValue;
  children: ReactNode;
}) {
  return (
    <ConfigCenterContext.Provider value={value}>
      {children}
    </ConfigCenterContext.Provider>
  );
}

export function useConfigCenter(): ConfigCenterContextValue | null {
  return useContext(ConfigCenterContext);
}

/**
 * Merges structured `ConfigCenterContextValue` with optional direct props so
 * `ConfigPage` consumes Context by default while preserving 100% compatibility
 * with standalone tests that pass props directly.
 */
export function resolveConfigCenterProps(
  context: ConfigCenterContextValue | null,
  directProps: Partial<FlatConfigCenterProps>,
): FlatConfigCenterProps {
  const flatContext: Partial<FlatConfigCenterProps> = context
    ? {
        ...context.state,
        ...context.navigation,
        ...context.profiles,
        ...context.llm,
        ...context.filters,
        ...context.messaging,
        ...context.runtime,
        ...context.io,
      }
    : {};

  const merged: Partial<FlatConfigCenterProps> = { ...flatContext };
  for (const [key, value] of Object.entries(directProps)) {
    if (value !== undefined) {
      (merged as Record<string, unknown>)[key] = value;
    }
  }

  if (!merged.config) {
    throw new Error(
      "ConfigPage requires either a surrounding ConfigCenterProvider or direct config props.",
    );
  }

  return merged as FlatConfigCenterProps;
}
