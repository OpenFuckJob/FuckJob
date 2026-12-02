import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import {
  FileSearchOutlined,
  SearchOutlined,
  SendOutlined,
  StopOutlined,
  SwapOutlined,
} from "@ant-design/icons";
import {
  IconBellAlert,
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
import type { JobProfile } from "@/types/app-config";
import type { JobListItem } from "@/types/job-detail";
import type { PlatformKind } from "@/types/rpa";

export type CommandGroupId = "actions" | "profiles" | "jobs";

interface PaletteItem {
  id: string;
  group: CommandGroupId;
  title: string;
  meta?: string;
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
  onSyncPlatform: (platform: "boss" | "liepin") => void;
  onOpenInsights: () => void;
  onOpenManualReview: () => void;
  onOpenQuickFilter: (filter: "silent" | "unread") => void;
  onOpenOfferComparison: () => void;
  onOpenDecisionAudit: () => void;
  onSendDailyDigest: () => void;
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

export function fuzzyScore(query: string, candidate: string): number {
  const normalizedQuery = query.trim().toLowerCase();
  if (!normalizedQuery) return 1;
  const normalizedCandidate = candidate.toLowerCase();
  const tokens = normalizedQuery.split(/\s+/).filter(Boolean);
  let total = 0;
  for (const token of tokens) {
    const tokenScore = scoreToken(token, normalizedCandidate);
    if (tokenScore <= 0) return 0;
    total += tokenScore;
  }
  return total;
}

function resolveJobPlatform(job: JobListItem): PlatformKind {
  if (job.platform === "51job" || job.id.startsWith("51job:")) return "51job";
  if (job.platform === "liepin" || job.id.startsWith("liepin:")) return "liepin";
  return "boss";
}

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
  onOpenOfferComparison,
  onOpenDecisionAudit,
  onSendDailyDigest,
  onStopAllTasks,
  onCycleTheme,
  onNavigateTab,
  onSelectProfile,
  onInspectJob,
}: CommandPaletteProps) {
  const [query, setQuery] = useState("");
  const [activeIndex, setActiveIndex] = useState(0);
  const listboxId = useId();
  const dialogRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const previousFocusRef = useRef<HTMLElement | null>(null);
  const itemRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    if (!open) return;
    previousFocusRef.current =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setQuery("");
    setActiveIndex(0);
    const focusTimer = window.setTimeout(() => {
      inputRef.current?.focus();
    }, 0);
    const handleWindowKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape") {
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

  const sections = useMemo(() => {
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
        score: Math.max(
          fuzzyScore(query, item.title),
          fuzzyScore(query, item.keywords),
        ),
      }))
      .filter((entry) => entry.score > 0)
      .sort((a, b) => b.score - a.score)
      .map((entry) => entry.item);

    const activeProfiles = profiles.filter((profile) => !profile.archived);
    const matchedProfiles: PaletteItem[] = activeProfiles
      .map((profile) => {
        const title = `切换方案 · ${profile.name}`;
        const score = Math.max(
          fuzzyScore(query, title),
          fuzzyScore(query, `${profile.name} 方案 profile ${profile.job_filter_config.query ?? ""}`),
        );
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

    const hasQuery = query.trim().length > 0;
    const matchedJobs: PaletteItem[] = jobs
      .map((job) => {
        const titleScore = fuzzyScore(query, job.title);
        const companyScore = fuzzyScore(query, job.company_name);
        const combinedScore = fuzzyScore(query, `${job.company_name} ${job.title}`);
        const score = hasQuery
          ? Math.max(titleScore, companyScore, combinedScore)
          : 1;
        return { job, score };
      })
      .filter((entry) => entry.score > 0)
      .sort((a, b) => {
        if (hasQuery && b.score !== a.score) return b.score - a.score;
        const unreadDiff = (b.job.unread_count ?? 0) - (a.job.unread_count ?? 0);
        if (unreadDiff !== 0) return unreadDiff;
        return (b.job.updated_at || b.job.created_at).localeCompare(
          a.job.updated_at || a.job.created_at,
        );
      })
      .slice(0, 8)
      .map(({ job }) => {
        const metaParts = [
          job.company_name,
          job.salary?.trim() || null,
          (job.unread_count ?? 0) > 0 ? `${job.unread_count} 未读` : null,
        ].filter(Boolean);
        return {
          id: `job:${job.id}`,
          group: "jobs" as const,
          title: job.title,
          meta: metaParts.join(" · "),
          keywords: `${job.company_name} ${job.title}`,
          icon: <PlatformBadgeIcon platform={resolveJobPlatform(job)} size={16} />,
          onSelect: () => onInspectJob(job.id),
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
    jobs,
    onCycleTheme,
    onInspectJob,
    onNavigateTab,
    onOpenDecisionAudit,
    onOpenInsights,
    onOpenManualReview,
    onOpenOfferComparison,
    onOpenQuickFilter,
    onSelectProfile,
    onSendDailyDigest,
    onStopAllTasks,
    onSyncPlatform,
    profiles,
    query,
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
            placeholder="搜索操作、方案或岗位…"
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
                      <span className="of-cmdk-item-main">
                        <span className="of-cmdk-item-title">{item.title}</span>
                        {item.meta && (
                          <span className="of-cmdk-item-meta">{item.meta}</span>
                        )}
                      </span>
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
