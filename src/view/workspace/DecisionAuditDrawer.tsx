import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Button,
  Collapse,
  Drawer,
  Empty,
  Input,
  Popconfirm,
  Segmented,
  Select,
  Skeleton,
  Space,
  Tag,
  Typography,
  message,
} from "antd";
import {
  DeleteOutlined,
  PlusOutlined,
  ReloadOutlined,
  SettingOutlined,
  StopOutlined,
  UndoOutlined,
} from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import { commandErrorMessage, type CommandResult } from "../../types/command";
import {
  formatAgentTraceTaskName,
  formatTokenCount,
  getAgentTraceTotalTokens,
  getAuditCategoryColor,
  getAuditCategoryLabel,
  isAgentTraceAccepted,
  normalizeEpochMs,
  type AgentRoundVerdict,
  type AgentTrace,
  type DecisionAuditRecord,
} from "../../types/audit";
import { formatRelativeTime } from "../../types/manual-review";
import type { PlatformKind } from "../../types/rpa";
import "./style.css";

export type AuditPlatformFilter = "all" | PlatformKind;
export type AuditDrawerTab = "decisions" | "traces";

export interface DecisionAuditDrawerProps {
  open: boolean;
  onClose: () => void;
  initialPlatform?: AuditPlatformFilter;
  initialCategory?: string;
  initialTab?: AuditDrawerTab;
  onBlacklistCompany?: (
    companyName: string,
  ) => void | boolean | { ok: boolean; warning?: string };
  onAddExcludeKeyword?: (
    keyword: string,
  ) => void | boolean | { ok: boolean; warning?: string };
  onAdjustRule?: (category: string) => void;
  globalCompanyBlacklist?: string[];
}

const DRAWER_TAB_OPTIONS: Array<{ value: AuditDrawerTab; label: string }> = [
  { value: "decisions", label: "投递决策" },
  { value: "traces", label: "AI 轨迹" },
];

function formatRoundVerdict(verdict: AgentRoundVerdict): {
  label: string;
  color: string;
  detail: string | null;
} {
  if (verdict.kind === "passed") {
    return { label: "通过", color: "green", detail: null };
  }
  const detail =
    ("reason" in verdict && verdict.reason ? verdict.reason : null) ??
    ("error" in verdict && verdict.error ? verdict.error : null);
  if (verdict.kind === "rejected") {
    return { label: "退回", color: "gold", detail };
  }
  return { label: "失败", color: "red", detail };
}

function parseTraceTimestampMs(startedAt: string): number {
  if (!startedAt) return 0;
  const parsed = Date.parse(startedAt);
  return Number.isFinite(parsed) ? parsed : 0;
}

const PLATFORM_OPTIONS: Array<{ value: AuditPlatformFilter; label: string }> = [
  { value: "all", label: "全部" },
  { value: "boss", label: "BOSS" },
  { value: "liepin", label: "猎聘" },
  { value: "51job", label: "51job" },
];

const BASE_CATEGORY_OPTIONS: Array<{ value: string; label: string }> = [
  { value: "all", label: "全部" },
  { value: "keyword", label: "关键词" },
  { value: "salary", label: "薪资" },
  { value: "company_cap", label: "同公司上限" },
  { value: "company_cooldown", label: "同公司冷却" },
  { value: "cross_platform_dup", label: "跨平台去重" },
  { value: "blacklist", label: "黑名单" },
  { value: "outsourcing", label: "外包过滤" },
  { value: "inactive", label: "不活跃" },
  { value: "headhunter", label: "猎头" },
  { value: "ai", label: "AI 语义" },
  { value: "greet_skip", label: "打招呼跳过" },
  { value: "greeted", label: "已打招呼" },
];

const COMPANY_GROUP_CATEGORIES = new Set([
  "company",
  "company_cap",
  "company_cooldown",
  "blacklist",
]);

function formatPlatformBadge(platform: string): { label: string; color: string } {
  if (platform === "51job" || platform === "job51") {
    return { label: "51job", color: "orange" };
  }
  if (platform === "liepin") {
    return { label: "猎聘", color: "purple" };
  }
  return { label: "BOSS", color: "green" };
}

function extractKeywordCandidate(title: string): string {
  const cleaned = title
    .replace(/[（(【\[][^）)】\]]*[）)】\]]/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  return cleaned || title.trim();
}

function handleMutationFeedback(
  result: void | boolean | { ok: boolean; warning?: string },
  messageApi: ReturnType<typeof message.useMessage>[0],
  successText: string,
): boolean {
  if (result === false) {
    messageApi.warning("当前配置存在错误，请先前往求职设置修正");
    return false;
  }
  if (result && typeof result === "object" && !result.ok) {
    if (result.warning) messageApi.warning(result.warning);
    return false;
  }
  messageApi.success(successText);
  return true;
}

export default function DecisionAuditDrawer({
  open,
  onClose,
  initialPlatform = "all",
  initialCategory = "all",
  initialTab = "decisions",
  onBlacklistCompany,
  onAddExcludeKeyword,
  onAdjustRule,
  globalCompanyBlacklist,
}: DecisionAuditDrawerProps) {
  const [activeTab, setActiveTab] = useState<AuditDrawerTab>(initialTab);
  const [platformFilter, setPlatformFilter] =
    useState<AuditPlatformFilter>(initialPlatform);
  const [categoryFilter, setCategoryFilter] = useState<string>(initialCategory);
  const [prevOpen, setPrevOpen] = useState(open);
  const [prevInitPlatform, setPrevInitPlatform] = useState(initialPlatform);
  const [prevInitCategory, setPrevInitCategory] = useState(initialCategory);
  const [prevInitTab, setPrevInitTab] = useState(initialTab);
  const [records, setRecords] = useState<DecisionAuditRecord[]>([]);
  const [loading, setLoading] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [traces, setTraces] = useState<AgentTrace[]>([]);
  const [tracesLoading, setTracesLoading] = useState(false);
  const [clearingTraces, setClearingTraces] = useState(false);
  const [unskippingId, setUnskippingId] = useState<string | null>(null);
  const [editingExcludeId, setEditingExcludeId] = useState<string | null>(null);
  const [excludeDraft, setExcludeDraft] = useState("");
  const [blacklistedCompanies, setBlacklistedCompanies] = useState<Record<string, boolean>>({});
  const configuredBlacklistSet = useMemo(() => {
    if (!globalCompanyBlacklist) return null;
    return new Set(
      globalCompanyBlacklist.map((name) => name.trim().toLowerCase()).filter(Boolean),
    );
  }, [globalCompanyBlacklist]);
  const [messageApi, contextHolder] = message.useMessage();
  const requestSeqRef = useRef(0);
  const traceSeqRef = useRef(0);

  if (
    open &&
    (!prevOpen ||
      prevInitPlatform !== initialPlatform ||
      prevInitCategory !== initialCategory ||
      prevInitTab !== initialTab)
  ) {
    setPrevOpen(true);
    setPrevInitPlatform(initialPlatform);
    setPrevInitCategory(initialCategory);
    setPrevInitTab(initialTab);
    setActiveTab(initialTab);
    setPlatformFilter(initialPlatform);
    setCategoryFilter(initialCategory);
    setEditingExcludeId(null);
  } else if (!open && prevOpen) {
    setPrevOpen(false);
  }

  const loadAudit = useCallback(
    async (platform: AuditPlatformFilter, category: string) => {
      const seq = ++requestSeqRef.current;
      setLoading(true);
      try {
        const backendPlatform = platform === "all" ? null : platform;
        const backendCategory =
          category === "all" || category === "greeted" || category === "company"
            ? null
            : category;
        const result = await invoke<CommandResult<DecisionAuditRecord[]>>(
          "list_decision_audit",
          {
            platform: backendPlatform,
            category: backendCategory,
            limit: 200,
          },
        );
        if (seq !== requestSeqRef.current) return;
        if (!result.success || !Array.isArray(result.data)) {
          messageApi.error(commandErrorMessage(result.error, "加载决策记录失败"));
          setRecords([]);
          return;
        }
        setRecords(result.data);
      } catch (error: unknown) {
        if (seq !== requestSeqRef.current) return;
        messageApi.error(error instanceof Error ? error.message : "加载决策记录失败");
        setRecords([]);
      } finally {
        if (seq === requestSeqRef.current) {
          setLoading(false);
        }
      }
    },
    [messageApi],
  );

  const loadTraces = useCallback(async () => {
    const seq = ++traceSeqRef.current;
    setTracesLoading(true);
    try {
      const result = await invoke<CommandResult<AgentTrace[]>>(
        "list_agent_traces",
        { limit: 80 },
      );
      if (seq !== traceSeqRef.current) return;
      if (!result.success || !Array.isArray(result.data)) {
        messageApi.error(commandErrorMessage(result.error, "加载 AI 轨迹失败"));
        setTraces([]);
        return;
      }
      setTraces(result.data);
    } catch (error: unknown) {
      if (seq !== traceSeqRef.current) return;
      messageApi.error(error instanceof Error ? error.message : "加载 AI 轨迹失败");
      setTraces([]);
    } finally {
      if (seq === traceSeqRef.current) {
        setTracesLoading(false);
      }
    }
  }, [messageApi]);

  useEffect(() => {
    if (!open) return;
    if (activeTab === "decisions") {
      void loadAudit(platformFilter, categoryFilter);
    } else {
      void loadTraces();
    }
  }, [activeTab, categoryFilter, loadAudit, loadTraces, open, platformFilter]);

  const categoryOptions = useMemo(() => {
    if (categoryFilter === "company") {
      return [
        BASE_CATEGORY_OPTIONS[0],
        { value: "company", label: "公司限制" },
        ...BASE_CATEGORY_OPTIONS.slice(1),
      ];
    }
    return BASE_CATEGORY_OPTIONS;
  }, [categoryFilter]);

  const visibleRecords = useMemo(() => {
    if (categoryFilter === "greeted") {
      return records.filter(
        (item) => item.outcome === "greeted" || item.category === "greeted",
      );
    }
    if (categoryFilter === "company") {
      return records.filter((item) => COMPANY_GROUP_CATEGORIES.has(item.category));
    }
    return records;
  }, [categoryFilter, records]);

  const handleUnskip = async (record: DecisionAuditRecord) => {
    setUnskippingId(record.id);
    try {
      const result = await invoke<CommandResult<boolean>>("unskip_processed_job", {
        jobId: record.job_id,
        auditId: record.id,
      });
      if (!result.success) {
        messageApi.error(commandErrorMessage(result.error, "解除跳过失败"));
        return;
      }
      setRecords((prev) => prev.filter((item) => item.id !== record.id));
      messageApi.success("已移出跳过名单，下次运行将重新评估");
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "解除跳过失败");
    } finally {
      setUnskippingId(null);
    }
  };

  const handleClear = async () => {
    setClearing(true);
    try {
      const result = await invoke<CommandResult<null>>("clear_decision_audit");
      if (!result.success) {
        messageApi.error(commandErrorMessage(result.error, "清空决策记录失败"));
        return;
      }
      setRecords([]);
      messageApi.success("已清空决策记录");
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "清空决策记录失败");
    } finally {
      setClearing(false);
    }
  };

  const handleClearTraces = async () => {
    setClearingTraces(true);
    try {
      const result = await invoke<CommandResult<null>>("clear_agent_traces");
      if (!result.success) {
        messageApi.error(commandErrorMessage(result.error, "清空 AI 轨迹失败"));
        return;
      }
      setTraces([]);
      messageApi.success("已清空 AI 轨迹");
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "清空 AI 轨迹失败");
    } finally {
      setClearingTraces(false);
    }
  };

  const handleConfirmExclude = (recordId: string) => {
    const trimmed = excludeDraft.trim();
    if (!trimmed || !onAddExcludeKeyword) return;
    const ok = handleMutationFeedback(
      onAddExcludeKeyword(trimmed),
      messageApi,
      `已添加排除词「${trimmed}」`,
    );
    if (ok && editingExcludeId === recordId) {
      setEditingExcludeId(null);
      setExcludeDraft("");
    }
  };

  const handleBlacklist = (companyName: string) => {
    const trimmed = companyName.trim();
    if (!trimmed || !onBlacklistCompany) return;
    const ok = handleMutationFeedback(
      onBlacklistCompany(trimmed),
      messageApi,
      `已屏蔽「${trimmed}」`,
    );
    if (ok && configuredBlacklistSet === null) {
      setBlacklistedCompanies((prev) => ({ ...prev, [trimmed]: true }));
    }
  };

  const drawerTitle =
    activeTab === "decisions"
      ? visibleRecords.length > 0
        ? `决策记录 · ${visibleRecords.length}`
        : "决策记录"
      : traces.length > 0
        ? `AI 调用轨迹 · ${traces.length}`
        : "AI 调用轨迹";

  return (
    <>
      {contextHolder}
      <Drawer
        title={drawerTitle}
        size={620}
        open={open}
        onClose={onClose}
        destroyOnHidden
        extra={
        activeTab === "decisions" ? (
          <Space size={6}>
            {onAdjustRule && (
              <Button
                size="small"
                icon={<SettingOutlined />}
                onClick={() => onAdjustRule(categoryFilter)}
              >
                调整筛选规则
              </Button>
            )}
            <Button
              size="small"
              icon={<ReloadOutlined />}
              loading={loading}
              onClick={() => void loadAudit(platformFilter, categoryFilter)}
            >
              刷新
            </Button>
            <Popconfirm
              title="清空全部决策记录？"
              okText="清空"
              cancelText="取消"
              okButtonProps={{ danger: true }}
              onConfirm={() => void handleClear()}
              disabled={records.length === 0 || clearing}
            >
              <Button
                size="small"
                danger
                type="text"
                icon={<DeleteOutlined />}
                disabled={records.length === 0}
                loading={clearing}
              >
                清空
              </Button>
            </Popconfirm>
          </Space>
        ) : (
          <Space size={6}>
            <Button
              size="small"
              icon={<ReloadOutlined />}
              loading={tracesLoading}
              onClick={() => void loadTraces()}
            >
              刷新
            </Button>
            <Popconfirm
              title="清空全部 AI 轨迹？"
              okText="清空"
              cancelText="取消"
              okButtonProps={{ danger: true }}
              onConfirm={() => void handleClearTraces()}
              disabled={traces.length === 0 || clearingTraces}
            >
              <Button
                size="small"
                danger
                type="text"
                icon={<DeleteOutlined />}
                disabled={traces.length === 0}
                loading={clearingTraces}
              >
                清空
              </Button>
            </Popconfirm>
          </Space>
        )
        }
      >
        <div className="audit-drawer-body">
        <Segmented<AuditDrawerTab>
          size="small"
          block
          value={activeTab}
          onChange={setActiveTab}
          options={DRAWER_TAB_OPTIONS}
        />

        {activeTab === "decisions" ? (
          <>
            <div className="audit-filter-bar">
              <Segmented<AuditPlatformFilter>
                size="small"
                value={platformFilter}
                onChange={setPlatformFilter}
                options={PLATFORM_OPTIONS}
              />
              <Select
                size="small"
                virtual={false}
                aria-label="筛选决策分类"
                style={{ width: 144 }}
                value={categoryFilter}
                onChange={setCategoryFilter}
                options={categoryOptions}
              />
            </div>

            {loading && records.length === 0 ? (
              <Skeleton active paragraph={{ rows: 6 }} />
            ) : visibleRecords.length === 0 ? (
              <Empty
                image={Empty.PRESENTED_IMAGE_SIMPLE}
                description="暂无匹配的决策记录"
                style={{ padding: "48px 0" }}
              />
            ) : (
              <div className="audit-record-list">
                {visibleRecords.map((record) => {
                  const platformMeta = formatPlatformBadge(record.platform);
                  const categoryLabel = getAuditCategoryLabel(record.category, record.outcome);
                  const categoryColor = getAuditCategoryColor(record.category, record.outcome);
                  const isSkipped = record.outcome === "skipped";
                  const isEditingExclude = editingExcludeId === record.id;
                  const companyKey = record.company_name.trim();
                  const isBlacklisted = Boolean(
                    companyKey &&
                      (configuredBlacklistSet !== null
                        ? configuredBlacklistSet.has(companyKey.toLowerCase())
                        : blacklistedCompanies[companyKey]),
                  );
                  const tsMs = normalizeEpochMs(record.created_at);

                  return (
                    <div key={record.id} className="audit-record-card">
                      <div className="audit-record-top">
                        <div className="audit-record-heading">
                          <Tag color={platformMeta.color} style={{ margin: 0 }}>
                            {platformMeta.label}
                          </Tag>
                          <Typography.Text strong className="audit-record-title" title={record.title}>
                            {record.title || "未命名岗位"}
                          </Typography.Text>
                          {record.salary && (
                            <span className="audit-record-salary">{record.salary}</span>
                          )}
                        </div>
                        <div className="audit-record-tags">
                          <Tag color={categoryColor} style={{ margin: 0 }}>
                            {categoryLabel}
                          </Tag>
                          {record.ai_score != null && (
                            <Tag color="purple" style={{ margin: 0 }}>
                              AI {record.ai_score}
                            </Tag>
                          )}
                        </div>
                      </div>

                      <div className="audit-record-sub">
                        <span>{record.company_name || "未知公司"}</span>
                        {record.location?.trim() && (
                          <>
                            <span>·</span>
                            <span>{record.location.trim()}</span>
                          </>
                        )}
                        {tsMs > 0 && (
                          <>
                            <span>·</span>
                            <span>{formatRelativeTime(tsMs)}</span>
                          </>
                        )}
                      </div>

                      {(record.reason?.trim() || record.matched_rule?.trim()) && (
                        <div className="audit-record-reason">
                          {record.reason?.trim() && <span>{record.reason.trim()}</span>}
                          {record.matched_rule?.trim() && (
                            <span className="audit-record-rule">
                              命中 · {record.matched_rule.trim()}
                            </span>
                          )}
                        </div>
                      )}

                      {isSkipped && (
                        <div className="audit-record-actions">
                          <Button
                            size="small"
                            type="link"
                            icon={<UndoOutlined />}
                            loading={unskippingId === record.id}
                            onClick={() => void handleUnskip(record)}
                          >
                            解除跳过
                          </Button>
                          {onAddExcludeKeyword && (
                            <Button
                              size="small"
                              type="link"
                              icon={<PlusOutlined />}
                              onClick={() => {
                                if (isEditingExclude) {
                                  setEditingExcludeId(null);
                                  setExcludeDraft("");
                                } else {
                                  setEditingExcludeId(record.id);
                                  setExcludeDraft(extractKeywordCandidate(record.title));
                                }
                              }}
                            >
                              加排除词
                            </Button>
                          )}
                          {onBlacklistCompany && companyKey && (
                            <Button
                              size="small"
                              type="link"
                              danger
                              icon={<StopOutlined />}
                              disabled={isBlacklisted}
                              onClick={() => handleBlacklist(companyKey)}
                            >
                              {isBlacklisted ? "已拉黑" : "拉黑公司"}
                            </Button>
                          )}
                          {onAdjustRule && (
                            <Button
                              size="small"
                              type="link"
                              icon={<SettingOutlined />}
                              onClick={() => onAdjustRule(record.category)}
                            >
                              调规则
                            </Button>
                          )}
                        </div>
                      )}

                      {isEditingExclude && (
                        <div className="audit-inline-exclude">
                          <Input
                            size="small"
                            aria-label="新增排除词"
                            placeholder="输入排除关键词"
                            value={excludeDraft}
                            onChange={(event) => setExcludeDraft(event.target.value)}
                            onPressEnter={() => handleConfirmExclude(record.id)}
                          />
                          <Button
                            size="small"
                            type="primary"
                            disabled={!excludeDraft.trim()}
                            onClick={() => handleConfirmExclude(record.id)}
                          >
                            确认
                          </Button>
                          <Button
                            size="small"
                            onClick={() => {
                              setEditingExcludeId(null);
                              setExcludeDraft("");
                            }}
                          >
                            取消
                          </Button>
                        </div>
                      )}
                    </div>
                  );
                })}
              </div>
            )}
          </>
        ) : tracesLoading && traces.length === 0 ? (
          <Skeleton active paragraph={{ rows: 6 }} />
        ) : traces.length === 0 ? (
          <Empty
            image={Empty.PRESENTED_IMAGE_SIMPLE}
            description="暂无 AI 调用轨迹"
            style={{ padding: "48px 0" }}
          />
        ) : (
          <div className="audit-record-list">
            {traces.map((trace) => {
              const accepted = isAgentTraceAccepted(trace);
              const totalTokens = getAgentTraceTotalTokens(trace);
              const startedMs = parseTraceTimestampMs(trace.started_at);
              const taskLabel = formatAgentTraceTaskName(trace.task_name);

              return (
                <div key={trace.id} className="audit-record-card">
                  <div className="audit-record-top">
                    <div className="audit-record-heading">
                      <Typography.Text strong className="audit-record-title">
                        {taskLabel}
                      </Typography.Text>
                      <span className="audit-trace-id">{trace.id}</span>
                    </div>
                    <div className="audit-record-tags">
                      <Tag
                        color={
                          accepted
                            ? trace.stop === "recovered"
                              ? "cyan"
                              : "green"
                            : "red"
                        }
                        style={{ margin: 0 }}
                      >
                        {accepted
                          ? trace.stop === "recovered"
                            ? "重试通过"
                            : "已通过"
                          : "未通过"}
                      </Tag>
                    </div>
                  </div>

                  <div className="audit-record-sub">
                    <span>{trace.rounds.length} 轮</span>
                    <span>·</span>
                    <span>{trace.duration_ms} ms</span>
                    {totalTokens > 0 && (
                      <>
                        <span>·</span>
                        <span>{formatTokenCount(totalTokens)}</span>
                      </>
                    )}
                    {startedMs > 0 && (
                      <>
                        <span>·</span>
                        <span>{formatRelativeTime(startedMs)}</span>
                      </>
                    )}
                  </div>

                  {trace.error?.trim() && (
                    <div className="audit-trace-error">{trace.error.trim()}</div>
                  )}

                  {trace.rounds.length > 0 && (
                    <Collapse
                      size="small"
                      ghost
                      className="audit-trace-rounds"
                      items={trace.rounds.map((round) => {
                        const verdictMeta = formatRoundVerdict(round.verdict);
                        const roundTokens =
                          round.usage?.total_tokens ??
                          ((round.usage?.prompt_tokens ?? 0) +
                            (round.usage?.completion_tokens ?? 0));
                        return {
                          key: `${trace.id}-r${round.round}`,
                          label: (
                            <div className="audit-trace-round-head">
                              <span>第 {round.round} 轮</span>
                              <Tag color={verdictMeta.color} style={{ margin: 0 }}>
                                {verdictMeta.label}
                              </Tag>
                              {round.model && (
                                <span className="audit-trace-round-meta">
                                  {round.model}
                                </span>
                              )}
                              <span className="audit-trace-round-meta">
                                {round.duration_ms} ms
                              </span>
                              {roundTokens > 0 && (
                                <span className="audit-trace-round-meta">
                                  {formatTokenCount(roundTokens)}
                                </span>
                              )}
                            </div>
                          ),
                          children: (
                            <div className="audit-trace-round-body">
                              {verdictMeta.detail && (
                                <div className="audit-trace-error">
                                  {verdictMeta.detail}
                                </div>
                              )}
                              <div className="audit-trace-section">
                                <span className="audit-trace-label">提示词</span>
                                <pre className="audit-trace-pre">
                                  {round.prompt || "无提示词"}
                                </pre>
                              </div>
                              <div className="audit-trace-section">
                                <span className="audit-trace-label">模型输出</span>
                                <pre className="audit-trace-pre">
                                  {round.raw || "无输出"}
                                </pre>
                              </div>
                            </div>
                          ),
                        };
                      })}
                    />
                  )}
                </div>
              );
            })}
          </div>
        )}
        </div>
      </Drawer>
    </>
  );
}
