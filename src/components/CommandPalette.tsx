import { useCallback, useDeferredValue, useEffect, useId, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { App as AntdApp } from "antd";
import { invoke } from "@tauri-apps/api/core";
import {
  DownloadOutlined,
  FileSearchOutlined,
  SearchOutlined,
  SendOutlined,
  StopOutlined,
  SwapOutlined,
} from "@ant-design/icons";
import {
  IconBellAlert,
  IconCalendarSpark,
  IconClockRepeat,
  IconKanbanFlow,
  IconRefreshSync,
  IconReplyPulse,
  IconSendFlow,
  IconSliders,
  IconSparkles,
  IconSun,
  PlatformBadgeIcon,
} from "@/components/icons";
import { exportTextFile } from "@/lib/export-file";
import type { JobProfile } from "@/types/app-config";
import { commandErrorMessage, type CommandResult } from "@/types/command";
import {
  formatWorkspaceSearchField,
  type JobListItem,
  type WorkspaceSearchHit,
} from "@/types/job-detail";
import type { PlatformKind } from "@/types/rpa";
import type { QuickFilter } from "@/view/job-data";

export type CommandGroupId = "actions" | "profiles" | "jobs";

interface PaletteItem {
  id: string;
  group: CommandGroupId;
  title: string;
  meta?: string;
  matchFieldLabel?: string;
  snippet?: string;
  shortcut?: string;
  keywords: string;
  icon: ReactNode;
  onSelect: () => void;
}

export interface CommandPaletteProps {
  open: boolean;
  onClose: () => void;
  profiles: JobProfile[];
  activeProfileId: string;
  jobs: JobListItem[];
  onSyncPlatform: (platform: "boss" | "liepin" | "51job") => void;
  onOpenInsights: () => void;
  onOpenManualReview: () => void;
  onOpenQuickFilter: (filter: QuickFilter) => void;
  onOpenInterviewAgenda?: () => void;
  onOpenOfferComparison: () => void;
  onOpenDecisionAudit: () => void;
  onSendDailyDigest: () => void;
  onExportWeeklyReview?: () => void;
  onStopAllTasks: () => void;
  onCycleTheme: () => void;
  onNavigateTab: (tab: "workspace" | "job-data" | "config") => void;
  onSelectProfile: (profileId: string) => void;
  onInspectJob: (jobId: string) => void;
}

const GROUP_LABELS: Record<CommandGroupId, string> = {
  actions: "快捷操作",
  profiles: "求职方案",
  jobs: "岗位直达",
};

const GROUP_ORDER: CommandGroupId[] = ["actions", "profiles", "jobs"];

function scoreToken(token: string, text: string): number {
  const directIdx = text.indexOf(token);
  if (directIdx !== -1) {
    if (directIdx === 0) return 140;
    const prevChar = text[directIdx - 1];
    const boundaryBonus = /[\s·\-_/:]/.test(prevChar) ? 20 : 0;
    return 100 + boundaryBonus - Math.min(directIdx, 40);
  }

  let cursor = 0;
  let score = 0;
  let consecutive = 0;
  for (let i = 0; i < token.length; i += 1) {
    const ch = token[i];
    const found = text.indexOf(ch, cursor);
    if (found === -1) return 0;
    if (found === cursor) {
      consecutive += 1;
      score += 12 + consecutive * 4;
    } else {
      consecutive = 0;
      const boundary = found === 0 || /[\s·\-_/:]/.test(text[found - 1]);
      score += boundary ? 14 : 6;
    }
    cursor = found + 1;
  }
  return Math.max(1, score - Math.min(cursor - token.length, 30));
}

function scoreNormalizedTokens(tokens: string[], normalizedCandidate: string): number {
  if (tokens.length === 0) return 1;
  let total = 0;
  for (const token of tokens) {
    const tokenScore = scoreToken(token, normalizedCandidate);
    if (tokenScore <= 0) return 0;
    total += tokenScore;
  }
  return total;
}

export function fuzzyScore(query: string, candidate: string): number {
  const normalizedQuery = query.trim().toLowerCase();
  if (!normalizedQuery) return 1;
  const normalizedCandidate = candidate.toLowerCase();
  const tokens = normalizedQuery.split(/\s+/).filter(Boolean);
  return scoreNormalizedTokens(tokens, normalizedCandidate);
}

function resolvePlatformKind(platform?: string, id = ""): PlatformKind {
  if (platform === "51job" || platform === "job51" || id.startsWith("51job:")) return "51job";
  if (platform === "liepin" || id.startsWith("liepin:")) return "liepin";
  return "boss";
}

function buildWeeklyReviewFilename(now: Date = new Date()): string {
  const pad = (n: number) => String(n).padStart(2, "0");
  return `offerflow-weekly-review-${now.getFullYear()}${pad(now.getMonth() + 1)}${pad(now.getDate())}.md`;
}

function extractLocalSnippet(text: string, query: string): string {
  const compact = text.replace(/\s+/g, " ").trim();
  if (compact.length <= 80) return compact;
  const firstToken = query.trim().toLowerCase().split(/\s+/).filter(Boolean)[0] ?? "";
  if (!firstToken) return `${compact.slice(0, 78)}…`;
  const idx = compact.toLowerCase().indexOf(firstToken);
  if (idx < 0) return `${compact.slice(0, 78)}…`;
  const start = Math.max(0, idx - 20);
  const end = Math.min(compact.length, idx + firstToken.length + 50);
  return `${start > 0 ? "…" : ""}${compact.slice(start, end)}${end < compact.length ? "…" : ""}`;
}

const REMOTE_SEARCH_DEBOUNCE_MS = 180;

export default function CommandPalette({
  open,
  onClose,
  profiles,
  activeProfileId,
  jobs,
  onSyncPlatform,
  onOpenInsights,
  onOpenManualReview,
  onOpenQuickFilter,
  onOpenInterviewAgenda,
  onOpenOfferComparison,
  onOpenDecisionAudit,
  onSendDailyDigest,
  onExportWeeklyReview,
  onStopAllTasks,
  onCycleTheme,
  onNavigateTab,
  onSelectProfile,
  onInspectJob,
}: CommandPaletteProps) {
  const [query, setQuery] = useState("");
  const deferredQuery = useDeferredValue(query);
  const [activeIndex, setActiveIndex] = useState(0);
  const [remoteHitsState, setRemoteHitsState] = useState<{
    query: string;
    hits: WorkspaceSearchHit[];
  }>({ query: "", hits: [] });
  const listboxId = useId();
  const dialogRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const previousFocusRef = useRef<HTMLElement | null>(null);
  const itemRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const searchRequestIdRef = useRef(0);
  const { message: appMessage } = AntdApp.useApp();
  const appMessageRef = useRef(appMessage);
  appMessageRef.current = appMessage;

  const handleExportWeeklyReview = useCallback(async () => {
    if (onExportWeeklyReview) {
      onExportWeeklyReview();
      return;
    }
    try {
      const result = await invoke<CommandResult<string>>("export_weekly_review_markdown", {
        days: 7,
      });
      if (!result?.success || !result.data) {
        appMessageRef.current?.error?.(
          commandErrorMessage(result?.error, "导出求职周报失败"),
        );
        return;
      }
      const status = await exportTextFile({
        defaultFilename: buildWeeklyReviewFilename(),
        content: result.data,
        mimeType: "text/markdown;charset=utf-8",
        filters: [{ name: "Markdown 文件", extensions: ["md"] }],
      });
      if (status === "saved") {
        appMessageRef.current?.success?.("已导出求职周报");
      }
    } catch (error: unknown) {
      appMessageRef.current?.error?.(
        error instanceof Error ? error.message : "导出求职周报失败",
      );
    }
  }, [onExportWeeklyReview]);

  useEffect(() => {
    const trimmed = query.trim();
    const requestId = ++searchRequestIdRef.current;
    if (!open || trimmed.length < 2) {
      setRemoteHitsState({ query: "", hits: [] });
      return;
    }
    const timer = window.setTimeout(() => {
      void (async () => {
        try {
          const result = await invoke<CommandResult<WorkspaceSearchHit[]>>(
            "search_job_workspace",
            { query: trimmed, limit: 18 },
          );
          if (searchRequestIdRef.current !== requestId) return;
          if (result?.success && Array.isArray(result.data)) {
            setRemoteHitsState({ query: trimmed, hits: result.data });
          } else {
            setRemoteHitsState({ query: trimmed, hits: [] });
          }
        } catch {
          if (searchRequestIdRef.current === requestId) {
            setRemoteHitsState({ query: trimmed, hits: [] });
          }
        }
      })();
    }, REMOTE_SEARCH_DEBOUNCE_MS);
    return () => {
      window.clearTimeout(timer);
      searchRequestIdRef.current += 1;
    };
  }, [open, query]);

  useEffect(() => {
    if (!open) return;
    previousFocusRef.current =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setQuery("");
    setActiveIndex(0);
    setRemoteHitsState({ query: "", hits: [] });
    const focusTimer = window.setTimeout(() => {
      inputRef.current?.focus();
    }, 0);
    const handleWindowKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape" && !event.isComposing && event.keyCode !== 229) {
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation();
        onCloseRef.current();
      }
    };
    window.addEventListener("keydown", handleWindowKeyDown, { capture: true });
    return () => {
      window.removeEventListener("keydown", handleWindowKeyDown, { capture: true });
      window.clearTimeout(focusTimer);
      const prev = previousFocusRef.current;
      previousFocusRef.current = null;
      if (prev && prev.isConnected) {
        prev.focus();
      }
    };
  }, [open]);

  const { indexedJobs, jobsById } = useMemo(() => {
    const byId = new Map<string, JobListItem>();
    const indexed = jobs.map((job) => {
      byId.set(job.id, job);
      const notesText = job.notes?.trim() ?? "";
      const latestMsgText = job.latest_message?.trim() ?? "";
      const tagsText = (job.tags ?? []).join(" ").trim();
      return {
        job,
        titleLower: job.title.toLowerCase(),
        companyLower: job.company_name.toLowerCase(),
        combinedLower: `${job.company_name} ${job.title}`.toLowerCase(),
        notesText,
        notesLower: notesText.toLowerCase(),
        latestMsgText,
        latestMsgLower: latestMsgText.toLowerCase(),
        tagsText,
        tagsLower: tagsText.toLowerCase(),
        platform: resolvePlatformKind(job.platform, job.id),
        salary: job.salary?.trim() || undefined,
        unreadCount: job.unread_count ?? 0,
        updatedAt: job.updated_at || job.created_at,
      };
    });
    return { indexedJobs: indexed, jobsById: byId };
  }, [jobs]);

  const sections = useMemo(() => {
    const trimmedQuery = deferredQuery.trim();
    const normalizedQuery = trimmedQuery.toLowerCase();
    const queryTokens = normalizedQuery ? normalizedQuery.split(/\s+/).filter(Boolean) : [];
    const hasQuery = queryTokens.length > 0;

    const quickActions: PaletteItem[] = [
      {
        id: "action:sync-boss",
        group: "actions",
        title: "同步 BOSS 状态",
        keywords: "同步 boss 状态 沟通 未读 sync",
        icon: <IconRefreshSync size={15} />,
        onSelect: () => onSyncPlatform("boss"),
      },
      {
        id: "action:sync-liepin",
        group: "actions",
        title: "同步猎聘状态",
        keywords: "同步 猎聘 liepin 状态 沟通 未读 sync",
        icon: <IconRefreshSync size={15} />,
        onSelect: () => onSyncPlatform("liepin"),
      },
      {
        id: "action:sync-51job",
        group: "actions",
        title: "同步 51job 投递状态",
        keywords: "sync 51job 前程无忧 投递 状态 同步",
        icon: <IconRefreshSync size={15} />,
        onSelect: () => onSyncPlatform("51job"),
      },
      {
        id: "action:open-insights",
        group: "actions",
        title: "打开转化复盘",
        keywords: "转化 复盘 统计 回复率 归因 insights overview",
        icon: <IconReplyPulse size={15} />,
        onSelect: onOpenInsights,
      },
      {
        id: "action:open-manual-review",
        group: "actions",
        title: "打开待接手队列",
        keywords: "待接手 人工 审核 队列 manual review",
        icon: <IconBellAlert size={15} />,
        onSelect: onOpenManualReview,
      },
      {
        id: "action:filter-silent",
        group: "actions",
        title: "筛选沉默待跟进",
        keywords: "沉默 待跟进 跟进 沟通 silent",
        icon: <IconClockRepeat size={15} />,
        onSelect: () => onOpenQuickFilter("silent"),
      },
      {
        id: "action:filter-unread",
        group: "actions",
        title: "筛选未读优先",
        keywords: "未读 优先 消息 沟通 unread",
        icon: <IconReplyPulse size={15} />,
        onSelect: () => onOpenQuickFilter("unread"),
      },
      {
        id: "action:filter-interview",
        group: "actions",
        title: "筛选 · 约面与面试",
        keywords: "interview 面试 约面 offer",
        icon: <IconCalendarSpark size={15} />,
        onSelect: () => onOpenQuickFilter("interview"),
      },
      {
        id: "action:filter-high-match",
        group: "actions",
        title: "筛选 · 高匹配岗位",
        keywords: "high match 高匹配 AI 评分",
        icon: <IconSparkles size={15} />,
        onSelect: () => onOpenQuickFilter("high_match"),
      },
      {
        id: "action:open-agenda",
        group: "actions",
        title: "打开面试日程",
        keywords: "agenda schedule 面试 日程 冲突 日历",
        icon: <IconCalendarSpark size={15} />,
        onSelect: () => {
          if (onOpenInterviewAgenda) {
            onOpenInterviewAgenda();
          } else {
            onOpenQuickFilter("interview");
          }
        },
      },
      {
        id: "action:open-offer-compare",
        group: "actions",
        title: "打开 Offer 对比",
        keywords: "offer 对比 薪资 谈薪 compare",
        icon: <SwapOutlined style={{ fontSize: 14 }} />,
        onSelect: onOpenOfferComparison,
      },
      {
        id: "action:open-decision-audit",
        group: "actions",
        title: "打开决策记录",
        keywords: "决策 记录 审计 跳过 原因 audit",
        icon: <FileSearchOutlined style={{ fontSize: 14 }} />,
        onSelect: onOpenDecisionAudit,
      },
      {
        id: "action:send-daily-digest",
        group: "actions",
        title: "立即发送今日日报",
        keywords: "日报 今日 发送 通知 digest daily",
        icon: <SendOutlined style={{ fontSize: 14 }} />,
        onSelect: onSendDailyDigest,
      },
      {
        id: "action:export-weekly-review",
        group: "actions",
        title: "导出求职周报",
        keywords: "导出 求职 周报 复盘 markdown weekly review",
        icon: <DownloadOutlined style={{ fontSize: 14 }} />,
        onSelect: () => {
          void handleExportWeeklyReview();
        },
      },
      {
        id: "action:stop-all",
        group: "actions",
        title: "停止全部运行任务",
        keywords: "停止 全部 运行 任务 暂停 stop all tasks",
        icon: <StopOutlined style={{ fontSize: 14 }} />,
        onSelect: onStopAllTasks,
      },
      {
        id: "action:cycle-theme",
        group: "actions",
        title: "切换外观主题",
        keywords: "主题 外观 深色 浅色 跟随系统 theme dark light",
        icon: <IconSun size={15} />,
        onSelect: onCycleTheme,
      },
      {
        id: "action:nav-workspace",
        group: "actions",
        title: "跳转自动投递",
        shortcut: "⌘1",
        keywords: "跳转 自动投递 首页 工作台 workspace",
        icon: <IconSendFlow size={15} />,
        onSelect: () => onNavigateTab("workspace"),
      },
      {
        id: "action:nav-job-data",
        group: "actions",
        title: "跳转沟通与进度",
        shortcut: "⌘2",
        keywords: "跳转 沟通 进度 看板 岗位 job data kanban",
        icon: <IconKanbanFlow size={15} />,
        onSelect: () => onNavigateTab("job-data"),
      },
      {
        id: "action:nav-config",
        group: "actions",
        title: "跳转求职设置",
        shortcut: "⌘3",
        keywords: "跳转 求职设置 配置 设置 config settings",
        icon: <IconSliders size={15} />,
        onSelect: () => onNavigateTab("config"),
      },
    ];

    const matchedActions = quickActions
      .map((item) => ({
        item,
        score: hasQuery
          ? Math.max(
              scoreNormalizedTokens(queryTokens, item.title.toLowerCase()),
              scoreNormalizedTokens(queryTokens, item.keywords.toLowerCase()),
            )
          : 1,
      }))
      .filter((entry) => entry.score > 0)
      .sort((a, b) => b.score - a.score)
      .map((entry) => entry.item);

    const activeProfiles = profiles.filter((profile) => !profile.archived);
    const matchedProfiles: PaletteItem[] = activeProfiles
      .map((profile) => {
        const title = `切换方案 · ${profile.name}`;
        const score = hasQuery
          ? Math.max(
              scoreNormalizedTokens(queryTokens, title.toLowerCase()),
              scoreNormalizedTokens(
                queryTokens,
                `${profile.name} 方案 profile ${profile.job_filter_config.query ?? ""}`.toLowerCase(),
              ),
            )
          : 1;
        return { profile, title, score };
      })
      .filter((entry) => entry.score > 0)
      .sort((a, b) => b.score - a.score)
      .map(({ profile, title }) => ({
        id: `profile:${profile.id}`,
        group: "profiles" as const,
        title,
        meta: profile.id === activeProfileId ? "当前使用" : profile.job_filter_config.query || undefined,
        keywords: profile.name,
        icon: <IconSparkles size={15} />,
        onSelect: () => onSelectProfile(profile.id),
      }));

    const activeRemoteHits =
      trimmedQuery.length >= 2 && remoteHitsState.query === trimmedQuery
        ? remoteHitsState.hits
        : [];

    interface MergedJobCandidate {
      jobId: string;
      title: string;
      companyName: string;
      platform: PlatformKind;
      salary?: string;
      unreadCount: number;
      updatedAt: string;
      score: number;
      matchFieldLabel?: string;
      snippet?: string;
    }

    const mergedJobs = new Map<string, MergedJobCandidate>();

    for (const entry of indexedJobs) {
      const { job } = entry;
      const primaryScore = hasQuery
        ? Math.max(
            scoreNormalizedTokens(queryTokens, entry.titleLower),
            scoreNormalizedTokens(queryTokens, entry.companyLower),
            scoreNormalizedTokens(queryTokens, entry.combinedLower),
          )
        : 1;

      let score = primaryScore;
      let matchFieldLabel: string | undefined;
      let snippet: string | undefined;

      if (hasQuery && primaryScore <= 0) {
        const tagsScore = entry.tagsLower
          ? scoreNormalizedTokens(queryTokens, entry.tagsLower)
          : 0;
        const notesScore = entry.notesLower
          ? scoreNormalizedTokens(queryTokens, entry.notesLower)
          : 0;
        const latestMsgScore = entry.latestMsgLower
          ? scoreNormalizedTokens(queryTokens, entry.latestMsgLower)
          : 0;
        if (tagsScore >= notesScore && tagsScore >= latestMsgScore && tagsScore > 0) {
          score = Math.max(1, Math.round(tagsScore * 0.9));
          matchFieldLabel = formatWorkspaceSearchField("tags");
          snippet = (job.tags ?? []).join(" · ");
        } else if (notesScore >= latestMsgScore && notesScore > 0) {
          score = Math.max(1, Math.round(notesScore * 0.85));
          matchFieldLabel = formatWorkspaceSearchField("notes");
          snippet = extractLocalSnippet(entry.notesText, deferredQuery);
        } else if (latestMsgScore > 0) {
          score = Math.max(1, Math.round(latestMsgScore * 0.8));
          matchFieldLabel = formatWorkspaceSearchField("chat");
          snippet = extractLocalSnippet(entry.latestMsgText, deferredQuery);
        }
      }

      if (score <= 0) continue;
      mergedJobs.set(job.id, {
        jobId: job.id,
        title: job.title,
        companyName: job.company_name,
        platform: entry.platform,
        salary: entry.salary,
        unreadCount: entry.unreadCount,
        updatedAt: entry.updatedAt,
        score,
        matchFieldLabel,
        snippet,
      });
    }

    if (hasQuery && activeRemoteHits.length > 0) {
      for (const hit of activeRemoteHits) {
        const existing = mergedJobs.get(hit.job_id);
        const remoteSnippet = hit.snippet?.trim() || undefined;
        const isDeepField = hit.match_field !== "title" && hit.match_field !== "company";
        const remoteFieldLabel = isDeepField
          ? formatWorkspaceSearchField(hit.match_field)
          : undefined;

        if (existing) {
          existing.score = Math.max(existing.score, hit.score);
          if (remoteSnippet && isDeepField) {
            existing.snippet = remoteSnippet;
            existing.matchFieldLabel = remoteFieldLabel;
          }
        } else {
          const localJob = jobsById.get(hit.job_id);
          mergedJobs.set(hit.job_id, {
            jobId: hit.job_id,
            title: localJob?.title || hit.title,
            companyName: localJob?.company_name || hit.company_name,
            platform: resolvePlatformKind(localJob?.platform || hit.platform, hit.job_id),
            salary: localJob?.salary?.trim() || undefined,
            unreadCount: localJob?.unread_count ?? 0,
            updatedAt: localJob?.updated_at || localJob?.created_at || hit.updated_at,
            score: hit.score,
            matchFieldLabel: remoteSnippet && isDeepField ? remoteFieldLabel : undefined,
            snippet: remoteSnippet && isDeepField ? remoteSnippet : undefined,
          });
        }
      }
    }

    const jobResultLimit = hasQuery && activeRemoteHits.length > 0 ? 12 : 8;
    const matchedJobs: PaletteItem[] = Array.from(mergedJobs.values())
      .sort((a, b) => {
        if (hasQuery && b.score !== a.score) return b.score - a.score;
        const unreadDiff = b.unreadCount - a.unreadCount;
        if (unreadDiff !== 0) return unreadDiff;
        return b.updatedAt.localeCompare(a.updatedAt);
      })
      .slice(0, jobResultLimit)
      .map((entry) => {
        const metaParts = [
          entry.companyName,
          entry.salary || null,
          entry.unreadCount > 0 ? `${entry.unreadCount} 未读` : null,
        ].filter(Boolean);
        return {
          id: `job:${entry.jobId}`,
          group: "jobs" as const,
          title: entry.title,
          meta: metaParts.join(" · "),
          matchFieldLabel: entry.matchFieldLabel,
          snippet: entry.snippet,
          keywords: `${entry.companyName} ${entry.title}`,
          icon: <PlatformBadgeIcon platform={entry.platform} size={16} />,
          onSelect: () => onInspectJob(entry.jobId),
        };
      });

    const grouped: Record<CommandGroupId, PaletteItem[]> = {
      actions: matchedActions,
      profiles: matchedProfiles,
      jobs: matchedJobs,
    };

    return GROUP_ORDER.filter((group) => grouped[group].length > 0).map((group) => ({
      group,
      label: GROUP_LABELS[group],
      items: grouped[group],
    }));
  }, [
    activeProfileId,
    deferredQuery,
    handleExportWeeklyReview,
    indexedJobs,
    jobsById,
    onCycleTheme,
    onInspectJob,
    onNavigateTab,
    onOpenDecisionAudit,
    onOpenInsights,
    onOpenInterviewAgenda,
    onOpenManualReview,
    onOpenOfferComparison,
    onOpenQuickFilter,
    onSelectProfile,
    onSendDailyDigest,
    onStopAllTasks,
    onSyncPlatform,
    profiles,
    remoteHitsState,
  ]);

  const flatItems = useMemo(
    () => sections.flatMap((section) => section.items),
    [sections],
  );

  useEffect(() => {
    setActiveIndex(0);
  }, [query]);

  useEffect(() => {
    if (activeIndex >= flatItems.length && flatItems.length > 0) {
      setActiveIndex(0);
    }
  }, [activeIndex, flatItems.length]);

  useEffect(() => {
    const el = itemRefs.current[activeIndex];
    if (el && typeof el.scrollIntoView === "function") {
      el.scrollIntoView({ block: "nearest" });
    }
  }, [activeIndex]);

  if (!open) return null;

  const executeItem = (item: PaletteItem | undefined) => {
    if (!item) return;
    onClose();
    item.onSelect();
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      event.nativeEvent.stopImmediatePropagation?.();
      onClose();
      return;
    }
    if (event.key === "Tab") {
      const focusables = Array.from(
        dialogRef.current?.querySelectorAll<HTMLElement>(
          'input:not([disabled]), button:not([disabled]), [tabindex]:not([tabindex="-1"])',
        ) ?? [],
      ).filter((el) => el.isConnected);
      if (focusables.length === 0) return;
      event.preventDefault();
      const currentIndex = focusables.indexOf(document.activeElement as HTMLElement);
      const nextIndex =
        currentIndex === -1
          ? event.shiftKey
            ? focusables.length - 1
            : 0
          : (currentIndex + (event.shiftKey ? -1 : 1) + focusables.length) % focusables.length;
      focusables[nextIndex]?.focus();
      return;
    }
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    if (flatItems.length === 0) return;
    if (event.key === "ArrowDown") {
      event.preventDefault();
      setActiveIndex((prev) => (prev + 1) % flatItems.length);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      setActiveIndex((prev) => (prev - 1 + flatItems.length) % flatItems.length);
    } else if (event.key === "Enter") {
      event.preventDefault();
      executeItem(flatItems[activeIndex]);
    }
  };

  const activeOptionId =
    flatItems.length > 0 && activeIndex >= 0 && activeIndex < flatItems.length
      ? `${listboxId}-option-${activeIndex}`
      : undefined;

  let runningIndex = 0;

  return (
    <div
      className="of-cmdk-backdrop"
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div
        ref={dialogRef}
        className="of-cmdk-dialog"
        role="dialog"
        aria-modal="true"
        aria-label="命令面板"
        onKeyDown={handleKeyDown}
      >
        <div className="of-cmdk-input-row">
          <SearchOutlined className="of-cmdk-search-icon" />
          <input
            ref={inputRef}
            type="text"
            className="of-cmdk-input"
            placeholder="搜索操作、方案、岗位或沟通记录…"
            aria-label="搜索命令或岗位"
            aria-controls={listboxId}
            aria-activedescendant={activeOptionId}
            value={query}
            onChange={(event) => setQuery(event.target.value)}
          />
          <kbd className="of-cmdk-esc">Esc</kbd>
        </div>

        <div id={listboxId} className="of-cmdk-body" role="listbox" aria-label="命令列表">
          {sections.length === 0 ? (
            <div className="of-cmdk-empty">未找到匹配项</div>
          ) : (
            sections.map((section) => (
              <div key={section.group} className="of-cmdk-group">
                <div className="of-cmdk-group-label">{section.label}</div>
                {section.items.map((item) => {
                  const index = runningIndex;
                  runningIndex += 1;
                  const active = index === activeIndex;
                  return (
                    <button
                      key={item.id}
                      id={`${listboxId}-option-${index}`}
                      ref={(node) => {
                        itemRefs.current[index] = node;
                      }}
                      type="button"
                      role="option"
                      aria-selected={active}
                      className={`of-cmdk-item${active ? " is-active" : ""}`}
                      onFocus={() => setActiveIndex(index)}
                      onMouseEnter={() => setActiveIndex(index)}
                      onClick={() => executeItem(item)}
                    >
                      <span className="of-cmdk-item-icon">{item.icon}</span>
                      {item.snippet ? (
                        <span
                          className="of-cmdk-item-main"
                          style={{ flexDirection: "column", alignItems: "stretch", gap: 3 }}
                        >
                          <span
                            style={{
                              display: "flex",
                              alignItems: "baseline",
                              justifyContent: "space-between",
                              gap: 10,
                              minWidth: 0,
                            }}
                          >
                            <span className="of-cmdk-item-title">{item.title}</span>
                            {item.meta && <span className="of-cmdk-item-meta">{item.meta}</span>}
                          </span>
                          <span
                            className="of-cmdk-item-snippet"
                            style={{
                              display: "flex",
                              alignItems: "center",
                              gap: 6,
                              minWidth: 0,
                              fontSize: 11.5,
                              color: "var(--of-text-muted)",
                            }}
                          >
                            {item.matchFieldLabel && (
                              <span
                                className="of-cmdk-match-tag"
                                style={{
                                  flexShrink: 0,
                                  padding: "0 6px",
                                  borderRadius: 4,
                                  background: "var(--of-accent)",
                                  color: "#fff",
                                  fontSize: 10.5,
                                  fontWeight: 600,
                                  lineHeight: "17px",
                                }}
                              >
                                {item.matchFieldLabel}
                              </span>
                            )}
                            <span
                              style={{
                                overflow: "hidden",
                                textOverflow: "ellipsis",
                                whiteSpace: "nowrap",
                                minWidth: 0,
                                flex: 1,
                              }}
                              title={item.snippet}
                            >
                              {item.snippet}
                            </span>
                          </span>
                        </span>
                      ) : (
                        <span className="of-cmdk-item-main">
                          <span className="of-cmdk-item-title">{item.title}</span>
                          {item.meta && (
                            <span className="of-cmdk-item-meta">{item.meta}</span>
                          )}
                        </span>
                      )}
                      {item.shortcut && (
                        <kbd className="of-cmdk-shortcut">{item.shortcut}</kbd>
                      )}
                    </button>
                  );
                })}
              </div>
            ))
          )}
        </div>

        <div className="of-cmdk-footer">
          <span>↑↓ 选择</span>
          <span>·</span>
          <span>↵ 执行</span>
          <span>·</span>
          <span>Esc 关闭</span>
        </div>
      </div>
    </div>
  );
}
