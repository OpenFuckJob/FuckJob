import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Button,
  Collapse,
  Empty,
  Input,
  InputNumber,
  Popconfirm,
  Segmented,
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
  WarningOutlined,
} from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import type { ModelPricingEntry } from "@/types/app-config";
import { commandErrorMessage, type CommandResult } from "@/types/command";
import {
  formatCny,
  formatLlmTaskKind,
  formatTokenCount,
  type LlmUsageSummary,
} from "@/types/audit";

export type UsageRangeDays = 7 | 30 | 0;

export interface LlmUsagePanelProps {
  dailyBudgetCny?: number | null;
  onDailyBudgetChange?: (next: number | null) => void;
  modelPricing?: ModelPricingEntry[];
  onUpdatePricing?: (next: ModelPricingEntry[]) => void;
}

const RANGE_OPTIONS: Array<{ label: string; value: UsageRangeDays }> = [
  { label: "近 7 天", value: 7 },
  { label: "近 30 天", value: 30 },
  { label: "全部", value: 0 },
];

function computeBarPercent(value: number, maxValue: number): number {
  if (!Number.isFinite(value) || value <= 0 || !Number.isFinite(maxValue) || maxValue <= 0) {
    return 0;
  }
  return Math.min(100, Math.max(4, Math.round((value / maxValue) * 100)));
}

function emptySummary(days: number, dailyBudgetCny?: number | null): LlmUsageSummary {
  return {
    days,
    total_calls: 0,
    total_prompt_tokens: 0,
    total_completion_tokens: 0,
    total_tokens: 0,
    total_cost_cny: 0,
    today_tokens: 0,
    today_cost_cny: 0,
    daily_budget_cny: dailyBudgetCny ?? null,
    budget_exceeded: false,
    daily: [],
    by_task: [],
    by_model: [],
  };
}

interface BreakdownRow {
  key: string;
  label: string;
  calls: number;
  total_tokens: number;
  estimated_cost_cny: number;
}

function UsageBreakdownList({
  title,
  rows,
}: {
  title: string;
  rows: BreakdownRow[];
}) {
  const maxCost = useMemo(
    () => rows.reduce((max, row) => Math.max(max, row.estimated_cost_cny), 0),
    [rows],
  );
  const maxTokens = useMemo(
    () => rows.reduce((max, row) => Math.max(max, row.total_tokens), 0),
    [rows],
  );

  return (
    <div className="rounded-lg border border-[var(--of-border)] bg-[var(--of-surface-subtle)] p-3">
      <div className="mb-2.5 flex items-center justify-between">
        <Typography.Text strong className="text-xs">
          {title}
        </Typography.Text>
        <Typography.Text type="secondary" className="text-[11px] tabular-nums">
          {rows.length} 项
        </Typography.Text>
      </div>
      {rows.length === 0 ? (
        <Empty
          image={Empty.PRESENTED_IMAGE_SIMPLE}
          description="暂无调用记录"
          className="!my-3"
        />
      ) : (
        <div className="flex flex-col gap-2.5">
          {rows.map((row) => {
            const pct =
              maxCost > 0
                ? computeBarPercent(row.estimated_cost_cny, maxCost)
                : computeBarPercent(row.total_tokens, maxTokens);
            return (
              <div key={row.key} className="flex flex-col gap-1">
                <div className="flex items-baseline justify-between gap-2 text-xs">
                  <span
                    className="min-w-0 truncate font-medium text-[var(--of-text)]"
                    title={row.label}
                  >
                    {row.label}
                  </span>
                  <span className="shrink-0 whitespace-nowrap text-[11px] tabular-nums text-[var(--of-text-muted)]">
                    {row.calls} 次 · {formatTokenCount(row.total_tokens)} ·{" "}
                    {formatCny(row.estimated_cost_cny)}
                  </span>
                </div>
                <div className="h-1.5 w-full overflow-hidden rounded-full bg-[var(--of-border)]">
                  <div
                    className="h-full rounded-full bg-[var(--of-accent)] transition-all"
                    style={{ width: `${pct}%` }}
                  />
                </div>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

export function LlmUsagePanel({
  dailyBudgetCny,
  onDailyBudgetChange,
  modelPricing,
  onUpdatePricing,
}: LlmUsagePanelProps) {
  const [days, setDays] = useState<UsageRangeDays>(7);
  const [summary, setSummary] = useState<LlmUsageSummary | null>(null);
  const [loading, setLoading] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [errorText, setErrorText] = useState<string | null>(null);
  const [messageApi, contextHolder] = message.useMessage();
  const reqSeqRef = useRef(0);

  const pricingEntries = modelPricing ?? [];

  const handleAddPricingEntry = () => {
    if (!onUpdatePricing) return;
    onUpdatePricing([
      ...pricingEntries,
      {
        model_pattern: "",
        input_per_million_cny: 1,
        output_per_million_cny: 2,
      },
    ]);
  };

  const handleUpdatePricingEntry = (
    index: number,
    patch: Partial<ModelPricingEntry>,
  ) => {
    if (!onUpdatePricing) return;
    onUpdatePricing(
      pricingEntries.map((entry, idx) =>
        idx === index ? { ...entry, ...patch } : entry,
      ),
    );
  };

  const handleRemovePricingEntry = (index: number) => {
    if (!onUpdatePricing) return;
    onUpdatePricing(pricingEntries.filter((_, idx) => idx !== index));
  };

  const loadSummary = useCallback(async (targetDays: UsageRangeDays) => {
    const seq = ++reqSeqRef.current;
    setLoading(true);
    setErrorText(null);
    try {
      const result = await invoke<CommandResult<LlmUsageSummary>>(
        "get_llm_usage_summary",
        { days: targetDays },
      );
      if (seq !== reqSeqRef.current) return;
      if (!result.success || !result.data || typeof result.data.total_calls !== "number") {
        setErrorText(commandErrorMessage(result.error, "加载模型用量失败"));
        return;
      }
      setSummary({
        ...result.data,
        daily: Array.isArray(result.data.daily) ? result.data.daily : [],
        by_task: Array.isArray(result.data.by_task) ? result.data.by_task : [],
        by_model: Array.isArray(result.data.by_model) ? result.data.by_model : [],
      });
    } catch (error: unknown) {
      if (seq !== reqSeqRef.current) return;
      setErrorText(error instanceof Error ? error.message : "加载模型用量失败");
    } finally {
      if (seq === reqSeqRef.current) {
        setLoading(false);
      }
    }
  }, []);

  useEffect(() => {
    void loadSummary(days);
  }, [days, loadSummary]);

  const handleClear = async () => {
    setClearing(true);
    try {
      const result = await invoke<CommandResult<null>>("clear_llm_usage_ledger");
      if (!result.success) {
        messageApi.error(commandErrorMessage(result.error, "清空用量记录失败"));
        return;
      }
      setSummary(emptySummary(days, dailyBudgetCny));
      messageApi.success("已清空用量记录");
      void loadSummary(days);
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "清空用量记录失败");
    } finally {
      setClearing(false);
    }
  };

  const effectiveBudget =
    dailyBudgetCny !== undefined ? dailyBudgetCny : (summary?.daily_budget_cny ?? null);

  const budgetExceeded = Boolean(
    summary?.budget_exceeded ||
      (effectiveBudget != null &&
        effectiveBudget > 0 &&
        summary != null &&
        summary.today_cost_cny >= effectiveBudget),
  );

  const dailyRows = useMemo(() => {
    if (!summary) return [];
    return [...summary.daily].sort((a, b) => a.date.localeCompare(b.date));
  }, [summary]);

  const maxDailyCost = useMemo(
    () => dailyRows.reduce((max, row) => Math.max(max, row.estimated_cost_cny), 0),
    [dailyRows],
  );
  const maxDailyTokens = useMemo(
    () => dailyRows.reduce((max, row) => Math.max(max, row.total_tokens), 0),
    [dailyRows],
  );

  const taskRows: BreakdownRow[] = useMemo(() => {
    if (!summary) return [];
    return [...summary.by_task]
      .sort(
        (a, b) =>
          b.estimated_cost_cny - a.estimated_cost_cny ||
          b.total_tokens - a.total_tokens ||
          b.calls - a.calls,
      )
      .map((item) => ({
        key: item.task_kind,
        label: formatLlmTaskKind(item.task_kind),
        calls: item.calls,
        total_tokens: item.total_tokens,
        estimated_cost_cny: item.estimated_cost_cny,
      }));
  }, [summary]);

  const modelRows: BreakdownRow[] = useMemo(() => {
    if (!summary) return [];
    return [...summary.by_model]
      .sort(
        (a, b) =>
          b.estimated_cost_cny - a.estimated_cost_cny ||
          b.total_tokens - a.total_tokens ||
          b.calls - a.calls,
      )
      .map((item) => ({
        key: item.model,
        label: item.model || "未知模型",
        calls: item.calls,
        total_tokens: item.total_tokens,
        estimated_cost_cny: item.estimated_cost_cny,
      }));
  }, [summary]);

  return (
    <div className="flex flex-col gap-4">
      {contextHolder}

      <div className="flex flex-wrap items-center justify-between gap-3">
        <Segmented<UsageRangeDays>
          size="small"
          value={days}
          onChange={setDays}
          options={RANGE_OPTIONS}
        />
        <Space size={8} wrap>
          {onDailyBudgetChange && (
            <div className="flex items-center gap-2">
              <Typography.Text className="text-xs font-medium text-[var(--of-text-secondary)]">
                每日预算
              </Typography.Text>
              <InputNumber<number>
                size="small"
                aria-label="每日预算"
                prefix="¥"
                min={0}
                step={1}
                precision={2}
                placeholder="不限"
                style={{ width: 112 }}
                value={effectiveBudget ?? null}
                onChange={(val) => {
                  if (val === null || val === undefined || val <= 0) {
                    onDailyBudgetChange(null);
                  } else {
                    onDailyBudgetChange(val);
                  }
                }}
              />
            </div>
          )}
          {budgetExceeded && (
            <Tag color="warning" icon={<WarningOutlined />} className="!mr-0">
              已超每日预算
            </Tag>
          )}
          <Button
            size="small"
            icon={<ReloadOutlined />}
            loading={loading}
            aria-label="刷新用量"
            onClick={() => void loadSummary(days)}
          />
          <Popconfirm
            title="清空全部用量记录？"
            okText="清空"
            cancelText="取消"
            okButtonProps={{ danger: true }}
            onConfirm={() => void handleClear()}
            disabled={clearing || (summary?.total_calls ?? 0) === 0}
          >
            <Button
              size="small"
              danger
              type="text"
              icon={<DeleteOutlined />}
              loading={clearing}
              disabled={(summary?.total_calls ?? 0) === 0}
            >
              清空记录
            </Button>
          </Popconfirm>
        </Space>
      </div>

      {loading && !summary ? (
        <Skeleton active paragraph={{ rows: 5 }} />
      ) : errorText ? (
        <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description={errorText} />
      ) : !summary ? (
        <Empty image={Empty.PRESENTED_IMAGE_SIMPLE} description="暂无用量记录" />
      ) : (
        <>
          <div className="grid grid-cols-2 gap-2.5 xl:grid-cols-4">
            <div className="rounded-lg border border-[var(--of-border)] bg-[var(--of-surface-subtle)] p-3">
              <div className="text-[11.5px] text-[var(--of-text-muted)]">今日用量</div>
              <div className="mt-1 text-base font-bold tabular-nums text-[var(--of-text)]">
                {formatCny(summary.today_cost_cny)} · {formatTokenCount(summary.today_tokens)}
              </div>
              {effectiveBudget != null && effectiveBudget > 0 && (
                <div
                  className={`mt-0.5 text-[11px] tabular-nums ${
                    budgetExceeded
                      ? "font-medium text-amber-700 [[data-theme='dark']_&]:text-amber-400"
                      : "text-[var(--of-text-subtle)]"
                  }`}
                >
                  上限 {formatCny(effectiveBudget)}
                </div>
              )}
            </div>

            <div className="rounded-lg border border-[var(--of-border)] bg-[var(--of-surface-subtle)] p-3">
              <div className="text-[11.5px] text-[var(--of-text-muted)]">周期费用</div>
              <div className="mt-1 text-base font-bold tabular-nums text-[var(--of-text)]">
                {formatCny(summary.total_cost_cny)}
              </div>
            </div>

            <div className="rounded-lg border border-[var(--of-border)] bg-[var(--of-surface-subtle)] p-3">
              <div className="text-[11.5px] text-[var(--of-text-muted)]">调用次数</div>
              <div className="mt-1 text-base font-bold tabular-nums text-[var(--of-text)]">
                {summary.total_calls.toLocaleString()}
              </div>
            </div>

            <div className="rounded-lg border border-[var(--of-border)] bg-[var(--of-surface-subtle)] p-3">
              <div className="text-[11.5px] text-[var(--of-text-muted)]">总 Token</div>
              <div className="mt-1 text-base font-bold tabular-nums text-[var(--of-text)]">
                {formatTokenCount(summary.total_tokens)}
              </div>
              <div className="mt-0.5 text-[11px] tabular-nums text-[var(--of-text-subtle)]">
                输入 {formatTokenCount(summary.total_prompt_tokens)} · 输出{" "}
                {formatTokenCount(summary.total_completion_tokens)}
              </div>
            </div>
          </div>

          {dailyRows.length > 0 && (
            <div className="rounded-lg border border-[var(--of-border)] bg-[var(--of-surface-subtle)] p-3">
              <div className="mb-2.5 flex items-center justify-between">
                <Typography.Text strong className="text-xs">
                  每日趋势
                </Typography.Text>
                <Typography.Text type="secondary" className="text-[11px] tabular-nums">
                  {dailyRows.length} 天
                </Typography.Text>
              </div>
              <div className="flex flex-col gap-2">
                {dailyRows.map((row) => {
                  const pct =
                    maxDailyCost > 0
                      ? computeBarPercent(row.estimated_cost_cny, maxDailyCost)
                      : computeBarPercent(row.total_tokens, maxDailyTokens);
                  return (
                    <div key={row.date} className="flex flex-col gap-1">
                      <div className="flex items-baseline justify-between gap-2 text-xs">
                        <span className="font-mono text-[11.5px] font-medium text-[var(--of-text)] tabular-nums">
                          {row.date}
                        </span>
                        <span className="shrink-0 whitespace-nowrap text-[11px] tabular-nums text-[var(--of-text-muted)]">
                          {row.calls} 次 · {formatTokenCount(row.total_tokens)} ·{" "}
                          {formatCny(row.estimated_cost_cny)}
                        </span>
                      </div>
                      <div className="h-1.5 w-full overflow-hidden rounded-full bg-[var(--of-border)]">
                        <div
                          className="h-full rounded-full bg-emerald-500 transition-all"
                          style={{ width: `${pct}%` }}
                        />
                      </div>
                    </div>
                  );
                })}
              </div>
            </div>
          )}

          <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
            <UsageBreakdownList title="任务类型" rows={taskRows} />
            <UsageBreakdownList title="模型" rows={modelRows} />
          </div>
        </>
      )}

      {onUpdatePricing && (
        <div className="rounded-lg border border-[var(--of-border)] bg-[var(--of-surface-subtle)]">
          <Collapse
            size="small"
            bordered={false}
            className="!bg-transparent"
            items={[
              {
                key: "custom-pricing",
                label: (
                  <Typography.Text strong className="text-xs">
                    {pricingEntries.length > 0
                      ? `自定义模型单价 · ${pricingEntries.length}`
                      : "自定义模型单价"}
                  </Typography.Text>
                ),
                children: (
                  <div className="flex flex-col gap-3">
                    <div className="flex items-center justify-between gap-2">
                      <Typography.Text type="secondary" className="text-[11px]">
                        单位 ¥ / 百万 Token
                      </Typography.Text>
                      <Button
                        size="small"
                        type="dashed"
                        icon={<PlusOutlined />}
                        onClick={handleAddPricingEntry}
                      >
                        新增单价
                      </Button>
                    </div>

                    {pricingEntries.length === 0 ? (
                      <Empty
                        image={Empty.PRESENTED_IMAGE_SIMPLE}
                        description="暂未配置自定义单价"
                        className="!my-2"
                      />
                    ) : (
                      <div className="flex flex-col gap-2">
                        {pricingEntries.map((entry, idx) => (
                          <div
                            key={idx}
                            className="grid grid-cols-1 gap-2 rounded-lg border border-[var(--of-border)] bg-[var(--of-surface)] p-2.5 md:grid-cols-[minmax(0,1.4fr)_120px_120px_32px] md:items-center"
                          >
                            <Input
                              size="small"
                              aria-label={`模型匹配 ${idx + 1}`}
                              placeholder="模型名称前缀，如 deepseek-chat"
                              value={entry.model_pattern}
                              onChange={(event) =>
                                handleUpdatePricingEntry(idx, {
                                  model_pattern: event.target.value,
                                })
                              }
                            />
                            <InputNumber<number>
                              size="small"
                              aria-label={`输入单价 ${idx + 1}`}
                              prefix="¥"
                              min={0}
                              step={0.5}
                              precision={2}
                              placeholder="输入单价"
                              className="!w-full"
                              value={entry.input_per_million_cny}
                              onChange={(value) =>
                                handleUpdatePricingEntry(idx, {
                                  input_per_million_cny:
                                    typeof value === "number" && Number.isFinite(value)
                                      ? value
                                      : 0,
                                })
                              }
                            />
                            <InputNumber<number>
                              size="small"
                              aria-label={`输出单价 ${idx + 1}`}
                              prefix="¥"
                              min={0}
                              step={0.5}
                              precision={2}
                              placeholder="输出单价"
                              className="!w-full"
                              value={entry.output_per_million_cny}
                              onChange={(value) =>
                                handleUpdatePricingEntry(idx, {
                                  output_per_million_cny:
                                    typeof value === "number" && Number.isFinite(value)
                                      ? value
                                      : 0,
                                })
                              }
                            />
                            <Button
                              size="small"
                              type="text"
                              danger
                              aria-label={`删除单价 ${idx + 1}`}
                              icon={<DeleteOutlined />}
                              onClick={() => handleRemovePricingEntry(idx)}
                            />
                          </div>
                        ))}
                      </div>
                    )}
                  </div>
                ),
              },
            ]}
          />
        </div>
      )}
    </div>
  );
}
