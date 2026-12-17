import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Button, Checkbox, Dropdown, Empty, Tag } from "antd";
import type { MenuProps } from "antd";
import {
  CalendarOutlined,
  DeleteOutlined,
  DownOutlined,
  EllipsisOutlined,
  FileTextOutlined,
  InboxOutlined,
  LeftOutlined,
  LinkOutlined,
  MessageOutlined,
  RightOutlined,
  StopOutlined,
} from "@ant-design/icons";
import { PlatformBadgeIcon } from "../../components/icons";
import { detectJobRiskSignals } from "../../lib/blacklist-presets";
import { formatSilentDuration, getSilentHours } from "../../lib/follow-up";
import { getJobPlatform, resolveEffectiveStage } from "../../lib/job-utils";
import type { InterviewJobAnalysis } from "../../types/analysis";
import {
  formatWorkspaceSearchField,
  type JobListItem,
  type JobPipelineStage,
  type WorkspaceSearchHit,
} from "../../types/job-detail";
import {
  CompanyLowReplyBadge,
  CrossPlatformSiblingPill,
  MatchScoreTag,
} from "./JobCardBadges";
import {
  formatMonthDayTime,
  STAGE_META,
  STAGE_OPTIONS,
  type KanbanLane,
  type KanbanSortMode,
  type SilentThreshold,
} from "./job-filters";

const STAGE_MENU_ITEMS: MenuProps["items"] = STAGE_OPTIONS.map((opt) => ({
  key: opt.value,
  label: opt.label,
}));

/* ────────── Job card renderer ────────── */

export const JobKanbanCard = memo(function JobKanbanCard({
  job,
  analysis,
  dragging,
  selectMode,
  selected,
  focused,
  searchMatchField,
  searchMatchSnippet,
  silentThreshold,
  onToggleSelect,
  onDragStart,
  onDragEnd,
  onOpenCard,
  onOpenChat,
  onOpenSource,
  onBlacklist,
  onDelete,
  onChangeStage,
}: {
  job: JobListItem;
  analysis?: InterviewJobAnalysis;
  dragging: boolean;
  selectMode: boolean;
  selected: boolean;
  focused: boolean;
  searchMatchField?: string;
  searchMatchSnippet?: string;
  silentThreshold: SilentThreshold;
  onToggleSelect: (jobId: string) => void;
  onDragStart: (jobId: string) => void;
  onDragEnd: () => void;
  onOpenCard: (job: JobListItem) => void;
  onOpenChat: (job: JobListItem) => void;
  onOpenSource: (job: JobListItem) => void;
  onBlacklist?: (companyName: string) => void;
  onDelete: (job: JobListItem) => void;
  onChangeStage: (job: JobListItem, stage: JobPipelineStage) => void;
}) {
  const platform = getJobPlatform(job);
  const stage = resolveEffectiveStage(job);
  const silentHours = getSilentHours(job);
  const showSilentChip = silentHours !== null && silentHours >= silentThreshold;
  const time = useMemo(() => formatMonthDayTime(job.created_at), [job.created_at]);
  const riskSignals = useMemo(
    () => detectJobRiskSignals(job),
    [job.title, job.company_name, job.detail],
  );

  const moreMenu = useMemo<MenuProps>(
    () => ({
      items: [
        ...(onBlacklist && job.company_name.trim()
          ? [
              {
                key: "blacklist",
                icon: <StopOutlined />,
                label: "拉黑公司",
                onClick: () => onBlacklist(job.company_name),
              },
            ]
          : []),
        {
          key: "delete",
          danger: true,
          icon: <DeleteOutlined />,
          label: "删除",
          onClick: () => onDelete(job),
        },
      ],
    }),
    [job, onBlacklist, onDelete],
  );

  const stageMenu = useMemo<MenuProps>(
    () => ({
      selectedKeys: [stage],
      items: STAGE_MENU_ITEMS,
      onClick: ({ key }) => onChangeStage(job, key as JobPipelineStage),
    }),
    [job, onChangeStage, stage],
  );

  const handleCardActivate = () => {
    if (selectMode) {
      onToggleSelect(job.id);
    } else {
      onOpenCard(job);
    }
  };

  return (
    <article
      className={`job-card${dragging ? " is-dragging" : ""}${selected ? " is-selected" : ""}${focused ? " job-card--focused" : ""}`}
      data-job-id={job.id}
      data-keyboard-focused={focused ? "true" : undefined}
      draggable={!selectMode}
      onDragStart={(event) => {
        if (selectMode) return;
        event.dataTransfer.setData("text/plain", job.id);
        event.dataTransfer.effectAllowed = "move";
        onDragStart(job.id);
      }}
      onDragEnd={onDragEnd}
    >
      <div className="job-card-top">
        {selectMode && (
          <span className="job-card-select">
            <Checkbox
              checked={selected}
              aria-label={`选择 ${job.title}`}
              onChange={() => onToggleSelect(job.id)}
            />
          </span>
        )}
        <button
          type="button"
          className="job-card-open-btn"
          title={selectMode ? "点击切换选中状态" : "点击打开详情，拖拽卡片切换阶段"}
          onClick={handleCardActivate}
        >
          <span className="job-card-title">{job.title}</span>
        </button>
        {(job.unread_count ?? 0) > 0 && (
          <span className="job-card-unread">未读 {job.unread_count}</span>
        )}
        <MatchScoreTag
          analysis={analysis}
          preMatchScore={job.pre_match_score}
          preMatchReason={job.pre_match_reason}
        />
      </div>

      <div className="job-card-company">
        <PlatformBadgeIcon platform={platform} size={15} />
        <span>{job.company_name}</span>
      </div>

      <div className="job-card-tags">
        {job.salary && <span className="job-card-chip salary">{job.salary}</span>}
        {job.location && <span className="job-card-chip">{job.location}</span>}
        {job.recruiter_active_time?.trim() && (
          <span className="job-card-chip">{job.recruiter_active_time.trim()}</span>
        )}
        <CrossPlatformSiblingPill siblings={job.cross_platform_siblings} />
        <CompanyLowReplyBadge stats={job.company_reply_stats} />
        {riskSignals.map((signal) => (
          <Tag
            key={signal.kind}
            color="volcano"
            style={{ margin: 0 }}
            title={`命中：${signal.matched}`}
          >
            {signal.label}
          </Tag>
        ))}
        {job.communication_status === "interview_invited" && (
          <span className="job-card-invite">收到约面</span>
        )}
        {job.hr_read && silentHours !== null && (
          <span className="job-card-chip" title="HR 已查看最后一条消息但未回复">
            已查看
          </span>
        )}
        {showSilentChip && (
          <span className="job-card-silent">{formatSilentDuration(silentHours)}</span>
        )}
        {job.interview_at && (
          <span className="job-card-chip" title={job.interview_at}>
            <CalendarOutlined /> {job.interview_at}
          </span>
        )}
        {job.notes && (
          <span className="job-card-chip" title={job.notes}>
            <FileTextOutlined /> 有笔记
          </span>
        )}
        {job.tags && job.tags.length > 0 && (
          <>
            {job.tags.slice(0, 2).map((tag) => (
              <Tag key={tag} color="geekblue" className="job-card-custom-tag">
                {tag}
              </Tag>
            ))}
            {job.tags.length > 2 && (
              <Tag
                className="job-card-custom-tag is-overflow"
                title={job.tags.slice(2).join("、")}
              >
                {`+${job.tags.length - 2}`}
              </Tag>
            )}
          </>
        )}
      </div>

      {job.latest_message?.trim() && (
        <div
          className={`job-card-preview${job.latest_message_received === true ? " is-received" : ""}`}
          title={job.latest_message}
        >
          {typeof job.latest_message_received === "boolean"
            ? job.latest_message_received
              ? "HR："
              : "我："
            : ""}
          {job.latest_message}
        </div>
      )}

      {searchMatchSnippet && (
        <div className="job-card-search-hit" title={searchMatchSnippet}>
          {searchMatchField && (
            <span className="job-card-search-hit-field">{searchMatchField}</span>
          )}
          <span className="job-card-search-hit-text">{searchMatchSnippet}</span>
        </div>
      )}

      <div className="job-card-foot">
        <div className="job-card-foot-left">
          <Dropdown trigger={["click"]} menu={stageMenu}>
            <button type="button" className="job-card-stage-pill" title="切换阶段">
              <span>{STAGE_META[stage].label}</span>
              <DownOutlined style={{ fontSize: 9 }} />
            </button>
          </Dropdown>
          <span className="job-card-time">{time}</span>
        </div>

        <div className="job-card-foot-right">
          {showSilentChip && (
            <button
              type="button"
              className="job-card-followup-btn"
              onClick={() => onOpenChat(job)}
            >
              跟进
            </button>
          )}
          <div className="job-card-actions">
            <Button
              size="small"
              type="text"
              icon={<MessageOutlined />}
              title="沟通"
              aria-label="沟通"
              onClick={() => onOpenChat(job)}
            />
            {job.source_url && (
              <Button
                size="small"
                type="text"
                icon={<LinkOutlined />}
                title="打开原网页"
                aria-label="打开原网页"
                onClick={() => onOpenSource(job)}
              />
            )}
            <Dropdown trigger={["click"]} menu={moreMenu}>
              <Button
                size="small"
                type="text"
                icon={<EllipsisOutlined />}
                title="更多"
                aria-label="更多"
              />
            </Dropdown>
          </div>
        </div>
      </div>
    </article>
  );
});

/* ────────── Kanban view ────────── */

const KANBAN_LANE_INITIAL_LIMIT = 40;
const KANBAN_LANE_PAGE_SIZE = 40;
const KANBAN_ESTIMATED_CARD_HEIGHT = 158;
const KANBAN_CARD_GAP = 8;
const KANBAN_VIRTUAL_OVERSCAN = 5;

function findFirstIndexAtOrAbove(offsets: number[], targetY: number, count: number): number {
  let lo = 0;
  let hi = count - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (offsets[mid + 1] <= targetY) {
      lo = mid + 1;
    } else {
      hi = mid;
    }
  }
  return lo;
}

export const KanbanLaneBody = memo(function KanbanLaneBody({
  lane,
  laneLimit,
  isDragOver,
  analyses,
  draggingId,
  selectMode,
  selectedIdSet,
  focusedJobId,
  searchHitsByJobId,
  silentThreshold,
  onLoadMore,
  onToggleSelect,
  onDragStart,
  onDragEnd,
  onOpenCard,
  onOpenChat,
  onOpenSource,
  onBlacklist,
  onDelete,
  onChangeStage,
}: {
  lane: KanbanLane & { jobs: JobListItem[] };
  laneLimit: number;
  isDragOver: boolean;
  analyses: Record<string, InterviewJobAnalysis>;
  draggingId: string | null;
  selectMode: boolean;
  selectedIdSet: ReadonlySet<string>;
  focusedJobId: string | null;
  searchHitsByJobId: Record<string, WorkspaceSearchHit>;
  silentThreshold: SilentThreshold;
  onLoadMore: (laneKey: string) => void;
  onToggleSelect: (jobId: string) => void;
  onDragStart: (jobId: string) => void;
  onDragEnd: () => void;
  onOpenCard: (job: JobListItem) => void;
  onOpenChat: (job: JobListItem) => void;
  onOpenSource: (job: JobListItem) => void;
  onBlacklist?: (companyName: string) => void;
  onDelete: (job: JobListItem) => void;
  onChangeStage: (job: JobListItem, stage: JobPipelineStage) => void;
}) {
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const rafRef = useRef<number | null>(null);
  const measuredHeightsRef = useRef<Map<string, number>>(new Map());
  const [viewportHeight, setViewportHeight] = useState(0);
  const [scrollTop, setScrollTop] = useState(0);
  const [measureTick, setMeasureTick] = useState(0);

  useEffect(() => {
    const el = bodyRef.current;
    if (!el) return;
    const updateHeight = () => {
      const next = el.clientHeight;
      setViewportHeight((prev) => (prev === next ? prev : next));
    };
    updateHeight();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(updateHeight);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    return () => {
      if (rafRef.current !== null && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(rafRef.current);
      }
    };
  }, []);

  const handleScroll = useCallback(() => {
    const el = bodyRef.current;
    if (!el) return;
    const nextTop = el.scrollTop;
    if (typeof requestAnimationFrame === "function") {
      if (rafRef.current !== null) cancelAnimationFrame(rafRef.current);
      rafRef.current = requestAnimationFrame(() => {
        rafRef.current = null;
        setScrollTop((prev) => (prev === nextTop ? prev : nextTop));
      });
    } else {
      setScrollTop((prev) => (prev === nextTop ? prev : nextTop));
    }
  }, []);

  // Only enable virtual windowing when the lane container has a real measured height
  // (jsdom tests report clientHeight === 0 and gracefully fall back to the 40-card window).
  const shouldVirtualize =
    viewportHeight > 0 && lane.jobs.length > KANBAN_LANE_INITIAL_LIMIT;

  const { offsets, totalHeight } = useMemo(() => {
    if (!shouldVirtualize) {
      return { offsets: [] as number[], totalHeight: 0 };
    }
    const count = lane.jobs.length;
    const nextOffsets = new Array<number>(count + 1);
    nextOffsets[0] = 0;
    const heights = measuredHeightsRef.current;
    for (let i = 0; i < count; i += 1) {
      const h = heights.get(lane.jobs[i].id) ?? KANBAN_ESTIMATED_CARD_HEIGHT;
      nextOffsets[i + 1] = nextOffsets[i] + h + KANBAN_CARD_GAP;
    }
    return {
      offsets: nextOffsets,
      totalHeight: Math.max(0, nextOffsets[count] - KANBAN_CARD_GAP),
    };
  }, [lane.jobs, measureTick, shouldVirtualize]);

  const focusedIdx = useMemo(
    () => (focusedJobId ? lane.jobs.findIndex((item) => item.id === focusedJobId) : -1),
    [focusedJobId, lane.jobs],
  );

  // Keep keyboard-focused card scrolled into view when virtualized
  useEffect(() => {
    if (!shouldVirtualize || focusedIdx < 0) return;
    const el = bodyRef.current;
    if (!el || offsets.length <= focusedIdx + 1) return;
    const itemTop = offsets[focusedIdx];
    const itemBottom = offsets[focusedIdx + 1] - KANBAN_CARD_GAP;
    if (itemTop < el.scrollTop) {
      el.scrollTop = itemTop;
      setScrollTop(itemTop);
    } else if (itemBottom > el.scrollTop + viewportHeight) {
      const targetTop = Math.max(0, itemBottom - viewportHeight);
      el.scrollTop = targetTop;
      setScrollTop(targetTop);
    }
  }, [focusedIdx, offsets, shouldVirtualize, viewportHeight]);

  const measureCardRef = useCallback(
    (jobId: string) => (node: HTMLDivElement | null) => {
      if (!node || !shouldVirtualize) return;
      const h = node.offsetHeight;
      if (h > 0 && measuredHeightsRef.current.get(jobId) !== h) {
        measuredHeightsRef.current.set(jobId, h);
        setMeasureTick((t) => t + 1);
      }
    },
    [shouldVirtualize],
  );

  const renderCard = (job: JobListItem) => {
    const hit = searchHitsByJobId[job.id];
    const showDeepHit = Boolean(
      hit &&
        hit.snippet?.trim() &&
        hit.match_field !== "title" &&
        hit.match_field !== "company",
    );
    return (
      <JobKanbanCard
        key={job.id}
        job={job}
        analysis={analyses[job.id]}
        dragging={draggingId === job.id}
        selectMode={selectMode}
        selected={selectedIdSet.has(job.id)}
        focused={focusedJobId === job.id}
        searchMatchField={
          showDeepHit ? formatWorkspaceSearchField(hit!.match_field) : undefined
        }
        searchMatchSnippet={showDeepHit ? hit!.snippet.trim() : undefined}
        silentThreshold={silentThreshold}
        onToggleSelect={onToggleSelect}
        onDragStart={onDragStart}
        onDragEnd={onDragEnd}
        onOpenCard={onOpenCard}
        onOpenChat={onOpenChat}
        onOpenSource={onOpenSource}
        onBlacklist={onBlacklist}
        onDelete={onDelete}
        onChangeStage={onChangeStage}
      />
    );
  };

  if (lane.jobs.length === 0) {
    return (
      <div ref={bodyRef} className="kanban-lane-body">
        <div className="kanban-empty">
          <InboxOutlined />
          <span>{isDragOver ? "松开移入此阶段" : lane.hint}</span>
        </div>
      </div>
    );
  }

  if (shouldVirtualize) {
    const count = lane.jobs.length;
    const rawStart = findFirstIndexAtOrAbove(offsets, scrollTop, count);
    const rawEnd = findFirstIndexAtOrAbove(offsets, scrollTop + viewportHeight, count) + 1;
    let startIdx = Math.max(0, rawStart - KANBAN_VIRTUAL_OVERSCAN);
    let endIdx = Math.min(count, rawEnd + KANBAN_VIRTUAL_OVERSCAN);
    if (focusedIdx >= 0) {
      if (focusedIdx < startIdx) startIdx = focusedIdx;
      if (focusedIdx >= endIdx) endIdx = Math.min(count, focusedIdx + 1);
    }
    const topPad = offsets[startIdx] ?? 0;
    const renderedEndY = endIdx > 0 ? (offsets[endIdx] ?? totalHeight) - KANBAN_CARD_GAP : 0;
    const bottomPad = endIdx < count ? Math.max(0, totalHeight - renderedEndY) : 0;
    const slice = lane.jobs.slice(startIdx, endIdx);

    return (
      <div ref={bodyRef} className="kanban-lane-body" onScroll={handleScroll}>
        <div
          className="kanban-virtual-list"
          data-virtualized="true"
          style={{
            display: "flex",
            flexDirection: "column",
            gap: KANBAN_CARD_GAP,
            paddingTop: topPad,
            paddingBottom: bottomPad,
            boxSizing: "border-box",
          }}
        >
          {slice.map((job) => (
            <div key={job.id} ref={measureCardRef(job.id)}>
              {renderCard(job)}
            </div>
          ))}
        </div>
      </div>
    );
  }

  const visibleLaneJobs = lane.jobs.slice(0, laneLimit);
  const remainingCount = lane.jobs.length - visibleLaneJobs.length;

  return (
    <div ref={bodyRef} className="kanban-lane-body">
      {visibleLaneJobs.map(renderCard)}
      {remainingCount > 0 && (
        <Button
          size="small"
          block
          className="kanban-load-more-btn"
          onClick={() => onLoadMore(lane.key)}
        >
          {`显示更多 · 剩余 ${remainingCount}`}
        </Button>
      )}
    </div>
  );
});

export interface KanbanViewProps {
  jobs: JobListItem[];
  visibleLanes: Array<KanbanLane & { jobs: JobListItem[] }>;
  analyses: Record<string, InterviewJobAnalysis>;
  sortMode: KanbanSortMode;
  selectMode: boolean;
  selectedIdSet: ReadonlySet<string>;
  focusedJobId: string | null;
  searchHitsByJobId: Record<string, WorkspaceSearchHit>;
  hideEmptyLanes: boolean;
  closedCollapsed: boolean;
  onClosedCollapsedChange: (collapsed: boolean) => void;
  silentThreshold: SilentThreshold;
  offerJobsCount: number;
  onOpenOfferComparison: () => void;
  onToggleSelect: (jobId: string) => void;
  onResetFilters: () => void;
  onOpenCard: (job: JobListItem) => void;
  onOpenChat: (job: JobListItem) => void;
  onOpenSource: (job: JobListItem) => void;
  onBlacklist?: (companyName: string) => void;
  onDelete: (job: JobListItem) => void;
  onChangeStage: (job: JobListItem, stage: JobPipelineStage) => void;
}

export const KanbanView = memo(function KanbanView({
  jobs,
  visibleLanes,
  analyses,
  sortMode,
  selectMode,
  selectedIdSet,
  focusedJobId,
  searchHitsByJobId,
  hideEmptyLanes,
  closedCollapsed,
  onClosedCollapsedChange,
  silentThreshold,
  offerJobsCount,
  onOpenOfferComparison,
  onToggleSelect,
  onResetFilters,
  onOpenCard,
  onOpenChat,
  onOpenSource,
  onBlacklist,
  onDelete,
  onChangeStage,
}: KanbanViewProps) {
  const [draggingId, setDraggingId] = useState<string | null>(null);
  const [dragOverLane, setDragOverLane] = useState<string | null>(null);
  const [laneLimits, setLaneLimits] = useState<Record<string, number>>({});

  useEffect(() => {
    setLaneLimits({});
  }, [hideEmptyLanes, sortMode]);

  useEffect(() => {
    if (!focusedJobId) return;
    for (const lane of visibleLanes) {
      const idx = lane.jobs.findIndex((item) => item.id === focusedJobId);
      if (idx >= 0) {
        const currentLimit = laneLimits[lane.key] ?? KANBAN_LANE_INITIAL_LIMIT;
        if (idx >= currentLimit) {
          setLaneLimits((prev) => ({
            ...prev,
            [lane.key]: Math.ceil((idx + 1) / KANBAN_LANE_PAGE_SIZE) * KANBAN_LANE_PAGE_SIZE,
          }));
        }
        break;
      }
    }
  }, [focusedJobId, laneLimits, visibleLanes]);

  const handleDragEnd = useCallback(() => {
    setDraggingId(null);
    setDragOverLane(null);
  }, []);

  const handleDropOnLane = useCallback(
    (lane: KanbanLane, event: React.DragEvent) => {
      event.preventDefault();
      const jobId = event.dataTransfer.getData("text/plain") || draggingId;
      setDraggingId(null);
      setDragOverLane(null);
      if (!jobId) return;
      const job = jobs.find((item) => item.id === jobId);
      if (!job) return;
      const currentStage = resolveEffectiveStage(job);
      if (lane.stages.includes(currentStage)) return;
      onChangeStage(job, lane.primaryStage);
    },
    [draggingId, jobs, onChangeStage],
  );

  const handleLoadMoreLane = useCallback((laneKey: string) => {
    setLaneLimits((prev) => ({
      ...prev,
      [laneKey]: (prev[laneKey] ?? KANBAN_LANE_INITIAL_LIMIT) + KANBAN_LANE_PAGE_SIZE,
    }));
  }, []);

  if (hideEmptyLanes && visibleLanes.length === 0) {
    return (
      <div className="kanban-empty-board">
        <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description="当前筛选条件下暂无岗位">
          <Button size="small" onClick={onResetFilters}>
            查看全部
          </Button>
        </Empty>
      </div>
    );
  }

  return (
    <div className="kanban-board">
      {visibleLanes.map((lane) => {
        const isCollapsed = Boolean(lane.collapsible && closedCollapsed && !hideEmptyLanes);
        const isDragOver = dragOverLane === lane.key;

        if (isCollapsed) {
          return (
            <div
              key={lane.key}
              className={`kanban-lane is-collapsed${isDragOver ? " is-drag-over" : ""}`}
              onDragOver={(event) => {
                event.preventDefault();
                setDragOverLane(lane.key);
              }}
              onDragLeave={() =>
                setDragOverLane((prev) => (prev === lane.key ? null : prev))
              }
              onDrop={(event) => handleDropOnLane(lane, event)}
            >
              <button
                type="button"
                className="kanban-collapsed-btn"
                title={`展开「${lane.label}」· ${lane.jobs.length}`}
                aria-label={`展开「${lane.label}」· ${lane.jobs.length}`}
                onClick={() => onClosedCollapsedChange(false)}
              >
                <LeftOutlined style={{ fontSize: 11, color: "var(--jd-muted)" }} />
                <span className="kanban-lane-dot" style={{ background: lane.color }} />
                <span className="kanban-lane-count" style={{ marginLeft: 0 }}>
                  {lane.jobs.length}
                </span>
                <span className="kanban-collapsed-title">{lane.label}</span>
              </button>
            </div>
          );
        }

        const laneLimit = laneLimits[lane.key] ?? KANBAN_LANE_INITIAL_LIMIT;

        return (
          <div
            className={`kanban-lane${isDragOver ? " is-drag-over" : ""}`}
            key={lane.key}
            onDragOver={(event) => {
              event.preventDefault();
              event.dataTransfer.dropEffect = "move";
              if (dragOverLane !== lane.key) setDragOverLane(lane.key);
            }}
            onDragLeave={(event) => {
              if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
                setDragOverLane((prev) => (prev === lane.key ? null : prev));
              }
            }}
            onDrop={(event) => handleDropOnLane(lane, event)}
          >
            <div className="kanban-lane-head" title={lane.hint}>
              <span className="kanban-lane-dot" style={{ background: lane.color }} />
              <span className="kanban-lane-title">{lane.label}</span>
              <span className="kanban-lane-count">{lane.jobs.length}</span>
              {lane.key === "offer" && offerJobsCount > 0 && (
                <Button
                  size="small"
                  type="link"
                  className="kanban-offer-compare-btn"
                  onClick={onOpenOfferComparison}
                >
                  {`对比 · ${offerJobsCount}`}
                </Button>
              )}
              {lane.collapsible && !hideEmptyLanes && (
                <Button
                  type="text"
                  size="small"
                  icon={<RightOutlined style={{ fontSize: 11 }} />}
                  title="折叠此列"
                  aria-label="折叠此列"
                  onClick={() => onClosedCollapsedChange(true)}
                  style={{ width: 22, height: 22, padding: 0 }}
                />
              )}
            </div>
            <KanbanLaneBody
              lane={lane}
              laneLimit={laneLimit}
              isDragOver={isDragOver}
              analyses={analyses}
              draggingId={draggingId}
              selectMode={selectMode}
              selectedIdSet={selectedIdSet}
              focusedJobId={focusedJobId}
              searchHitsByJobId={searchHitsByJobId}
              silentThreshold={silentThreshold}
              onLoadMore={handleLoadMoreLane}
              onToggleSelect={onToggleSelect}
              onDragStart={setDraggingId}
              onDragEnd={handleDragEnd}
              onOpenCard={onOpenCard}
              onOpenChat={onOpenChat}
              onOpenSource={onOpenSource}
              onBlacklist={onBlacklist}
              onDelete={onDelete}
              onChangeStage={onChangeStage}
            />
          </div>
        );
      })}
    </div>
  );
});

export default KanbanView;
