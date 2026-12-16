import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Button, Empty, Input, Modal, Spin, Tag, message } from "antd";
import { CopyOutlined, LinkOutlined, LoadingOutlined, ReloadOutlined } from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import type { CommandResult } from "../../types/command";
import { commandErrorMessage } from "../../types/command";
import type { ChatMessageRecord, JobDetail, JobPipelineStage } from "../../types/job-detail";
import { copyTextToClipboard } from "../../lib/clipboard";
import {
  FOLLOW_UP_STYLES,
  buildLocalFollowUpDraft,
  resolveFollowUpDraftPayload,
  type DraftFollowUpPayload,
  type FollowUpDraftSource,
  type FollowUpStyle,
} from "../../lib/follow-up";

/** 平台回执，不是双方说的话，居中弱化显示而不是塞进某一侧的气泡 */
const SYSTEM_MESSAGE_PREFIXES = [
  "简历文件：",
  "简历文件:",
  "对方已查看",
  "对方已同意",
  "您的附件简历",
  "对方拒绝",
  "对方已拒绝",
];

const isSystemMessage = (text: string): boolean => {
  const normalized = text.trim();
  return SYSTEM_MESSAGE_PREFIXES.some((prefix) => normalized.startsWith(prefix));
};

const formatDay = (time: number): string => {
  const date = new Date(time);
  const today = new Date();
  const sameYear = date.getFullYear() === today.getFullYear();
  const label = date.toLocaleDateString("zh-CN", {
    ...(sameYear ? {} : { year: "numeric" }),
    month: "long",
    day: "numeric",
  });
  const dayDiff = Math.round(
    (new Date(today.getFullYear(), today.getMonth(), today.getDate()).getTime() -
      new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime()) /
      86400000,
  );
  if (dayDiff === 0) return `今天 ${label}`;
  if (dayDiff === 1) return `昨天 ${label}`;
  return label;
};

const formatClock = (time: number): string =>
  new Date(time).toLocaleTimeString("zh-CN", {
    hour: "2-digit",
    minute: "2-digit",
  });

type ThreadItem =
  | { kind: "day"; key: string; label: string }
  | { kind: "system"; key: string; text: string }
  | { kind: "message"; key: string; message: ChatMessageRecord };

/// 按时间铺开消息，跨天时插入日期分隔条。日期只在变化时出现，
/// 同一天连着聊几十条不会被分隔条切碎
function buildThread(messages: ChatMessageRecord[]): ThreadItem[] {
  const items: ThreadItem[] = [];
  let lastDay = "";

  for (const msg of messages) {
    const day = new Date(msg.time).toDateString();
    if (day !== lastDay) {
      lastDay = day;
      items.push({ kind: "day", key: `day-${day}`, label: formatDay(msg.time) });
    }
    items.push(
      isSystemMessage(msg.text)
        ? { kind: "system", key: msg.id, text: msg.text.trim() }
        : { kind: "message", key: msg.id, message: msg },
    );
  }
  return items;
}

/** 对方头像取姓名首字；姓名缺失时退回一个中性占位 */
const avatarText = (name: string): string => name.trim().charAt(0) || "对";

const ChatBubble = ({ message: msg }: { message: ChatMessageRecord }) => {
  const mine = !msg.received;
  return (
    <div className={`chat-row ${mine ? "is-mine" : "is-peer"}`}>
      <div className="chat-avatar" title={mine ? "我" : msg.from_name}>
        {mine ? "我" : avatarText(msg.from_name)}
      </div>
      <div className="chat-bubble-wrap">
        <div className="chat-sender">
          {mine ? "我" : msg.from_name || "对方"}
          <span className="chat-time">{formatClock(msg.time)}</span>
        </div>
        <div className="chat-bubble">{msg.text}</div>
      </div>
    </div>
  );
};

export interface ChatThreadPanelProps {
  job: JobDetail & {
    effective_stage?: JobPipelineStage;
    latest_message_at?: number | null;
    unread_count?: number;
  };
  active?: boolean;
  inline?: boolean;
  showFollowUpBar?: boolean;
  onJobUpdated?: (updated: JobDetail) => void;
}

/**
 * 可内嵌于右侧 Inspector 抽屉或独立弹窗的沟通记录视图：
 * 加载后自动滚到底部，并在底部提供只读的快捷跟进话术栏（仅复制 + 打开原平台）。
 */
export const ChatThreadPanel = ({
  job,
  active = true,
  inline = false,
  showFollowUpBar = true,
  onJobUpdated,
}: ChatThreadPanelProps) => {
  const [messages, setMessages] = useState<ChatMessageRecord[]>([]);
  const [loading, setLoading] = useState(false);
  const [activeStyle, setActiveStyle] = useState<FollowUpStyle | null>(null);
  const [draftText, setDraftText] = useState("");
  const [draftSource, setDraftSource] = useState<FollowUpDraftSource | null>(null);
  const [draftLoading, setDraftLoading] = useState(false);
  const [draftDirty, setDraftDirty] = useState(false);
  const [pendingOverwriteStyle, setPendingOverwriteStyle] = useState<FollowUpStyle | null>(null);
  const [stageCue, setStageCue] = useState<{ stage: JobPipelineStage; label: string } | null>(null);
  const [updatingStage, setUpdatingStage] = useState(false);
  const [openingSource, setOpeningSource] = useState(false);
  const [messageApi, contextHolder] = message.useMessage();

  const threadRef = useRef<HTMLDivElement | null>(null);
  const bottomRef = useRef<HTMLDivElement | null>(null);
  const draftRequestRef = useRef(0);
  const activeJobIdRef = useRef(job.id);
  const loadedJobIdRef = useRef<string | null>(null);
  const stageCueSeqRef = useRef(0);

  useLayoutEffect(() => {
    activeJobIdRef.current = job.id;
  });

  useEffect(() => {
    setActiveStyle(null);
    setDraftText("");
    setDraftSource(null);
    setDraftLoading(false);
    setDraftDirty(false);
    setPendingOverwriteStyle(null);
    setStageCue(null);
    setUpdatingStage(false);
    draftRequestRef.current += 1;
    stageCueSeqRef.current += 1;
  }, [job.id]);

  const latestMessageAt = job.latest_message_at ?? null;
  const unreadCount = job.unread_count ?? 0;

  useEffect(() => {
    if (!active) return;
    let stale = false;
    const isJobSwitchOrInitial = loadedJobIdRef.current !== job.id;
    if (isJobSwitchOrInitial) {
      setLoading(true);
    }
    invoke<CommandResult<ChatMessageRecord[]>>("chat_messages_by_job", {
      jobId: job.id,
    })
      .then((result) => {
        if (stale) return;
        loadedJobIdRef.current = job.id;
        if (result.success && result.data) {
          const sorted = [...result.data].sort((a, b) => a.time - b.time);
          setMessages((prev) => {
            if (
              !isJobSwitchOrInitial &&
              prev.length === sorted.length &&
              prev.every(
                (item, idx) =>
                  item.id === sorted[idx].id &&
                  item.time === sorted[idx].time &&
                  item.text === sorted[idx].text,
              )
            ) {
              return prev;
            }
            return sorted;
          });
        } else if (isJobSwitchOrInitial) {
          setMessages([]);
        }
      })
      .catch(() => {
        if (!stale && isJobSwitchOrInitial) setMessages([]);
      })
      .finally(() => {
        if (!stale && isJobSwitchOrInitial) setLoading(false);
      });
    return () => {
      stale = true;
    };
  }, [active, job.id, latestMessageAt, unreadCount]);

  // Auto-scroll to bottom when messages load or tab becomes active
  useEffect(() => {
    if (!active || loading || messages.length === 0) return;
    if (threadRef.current) {
      threadRef.current.scrollTop = threadRef.current.scrollHeight;
    }
    bottomRef.current?.scrollIntoView({ behavior: "auto", block: "end" });
  }, [active, job.id, loading, messages.length]);

  const handleGenerateDraft = useCallback(
    async (style: FollowUpStyle) => {
      const requestId = ++draftRequestRef.current;
      setActiveStyle(style);
      setDraftSource(null);
      setDraftDirty(false);
      setPendingOverwriteStyle(null);
      setStageCue(null);
      setDraftLoading(true);
      try {
        let finalResult: CommandResult<DraftFollowUpPayload> | null = null;
        try {
          const primary = await invoke<CommandResult<DraftFollowUpPayload>>(
            "draft_followup_result",
            {
              jobId: job.id,
              style,
            },
          );
          if (primary?.success && primary.data != null) {
            finalResult = primary;
          }
        } catch {
          // Fall back to legacy draft_followup_message below
        }

        if (!finalResult) {
          finalResult = await invoke<CommandResult<DraftFollowUpPayload>>(
            "draft_followup_message",
            {
              jobId: job.id,
              style,
            },
          );
        }

        if (requestId !== draftRequestRef.current) return;
        if (finalResult?.success) {
          const resolved = resolveFollowUpDraftPayload(finalResult.data, style, job);
          setDraftText(resolved.text);
          setDraftSource(resolved.source);
        } else {
          setDraftText(buildLocalFollowUpDraft(style, job));
          setDraftSource("template");
        }
      } catch {
        if (requestId !== draftRequestRef.current) return;
        setDraftText(buildLocalFollowUpDraft(style, job));
        setDraftSource("template");
      } finally {
        if (requestId === draftRequestRef.current) {
          setDraftLoading(false);
        }
      }
    },
    [job],
  );

  const requestGenerateDraft = useCallback(
    (style: FollowUpStyle) => {
      if (draftDirty && draftText.trim()) {
        setPendingOverwriteStyle(style);
        return;
      }
      void handleGenerateDraft(style);
    },
    [draftDirty, draftText, handleGenerateDraft],
  );

  const handleCopyDraft = useCallback(async () => {
    const text = draftText.trim();
    if (!text) return;
    const ok = await copyTextToClipboard(text);
    if (ok) {
      messageApi.success("已复制话术");
      const currentStage = job.effective_stage ?? job.pipeline_stage ?? null;
      if (
        activeStyle === "confirm_interview" &&
        currentStage !== "interview_scheduled" &&
        currentStage !== "interviewing" &&
        currentStage !== "offer"
      ) {
        setStageCue({ stage: "interview_scheduled", label: "已约面" });
      } else if (activeStyle === "polite_decline" && currentStage !== "rejected") {
        setStageCue({ stage: "rejected", label: "已婉拒" });
      } else {
        setStageCue(null);
      }
    } else {
      messageApi.warning("复制失败，请手动选中复制");
    }
  }, [activeStyle, draftText, job.effective_stage, job.pipeline_stage, messageApi]);

  const handleApplyStageCue = useCallback(async () => {
    if (!stageCue || updatingStage) return;
    const targetJobId = job.id;
    const targetStage = stageCue.stage;
    const label = stageCue.label;
    const seq = ++stageCueSeqRef.current;
    setUpdatingStage(true);
    try {
      const result = await invoke<CommandResult<JobDetail>>("job_update_crm", {
        id: targetJobId,
        patch: { pipeline_stage: targetStage },
      });
      if (activeJobIdRef.current !== targetJobId || stageCueSeqRef.current !== seq) {
        return;
      }
      if (!result?.success) {
        messageApi.error(commandErrorMessage(result?.error ?? null, "更新推进阶段失败"));
        return;
      }
      if (result.data) {
        onJobUpdated?.(result.data);
      }
      setStageCue(null);
      messageApi.success(`已更新为「${label}」`);
    } catch (error: unknown) {
      if (activeJobIdRef.current !== targetJobId || stageCueSeqRef.current !== seq) return;
      messageApi.error(error instanceof Error ? error.message : "更新推进阶段失败");
    } finally {
      if (activeJobIdRef.current === targetJobId && stageCueSeqRef.current === seq) {
        setUpdatingStage(false);
      }
    }
  }, [job.id, messageApi, onJobUpdated, stageCue, updatingStage]);

  const handleOpenSource = useCallback(async () => {
    if (!job.source_url) return;
    setOpeningSource(true);
    try {
      const result = await invoke<CommandResult<void>>("job_open_source", { id: job.id });
      if (!result.success) {
        messageApi.error(commandErrorMessage(result.error, "打开原平台失败"));
      }
    } catch (error: unknown) {
      messageApi.error(error instanceof Error ? error.message : "打开原平台失败");
    } finally {
      setOpeningSource(false);
    }
  }, [job.id, job.source_url, messageApi]);

  const thread = useMemo(() => buildThread(messages), [messages]);
  const peerCount = messages.filter((msg) => msg.received).length;
  const peerName =
    messages.find((msg) => msg.received)?.from_name.trim() || "对方";

  return (
    <div className={`chat-panel${inline ? " is-inline" : ""}`}>
      {contextHolder}
      <div className="chat-panel-messages">
        {loading ? (
          <div className="chat-placeholder">
            <Spin />
          </div>
        ) : messages.length === 0 ? (
          <div className="chat-placeholder">
            <Empty description="暂无沟通记录" image={Empty.PRESENTED_IMAGE_SIMPLE} />
          </div>
        ) : (
          <>
            <div className="chat-legend">
              <Tag color="default">
                {peerName} · {peerCount}
              </Tag>
              <Tag color="blue">
                我 · {messages.length - peerCount}
              </Tag>
              <span className="chat-legend-company">{job.company_name}</span>
            </div>
            <div className="chat-thread" ref={threadRef}>
              {thread.map((item) =>
                item.kind === "day" ? (
                  <div className="chat-day" key={item.key}>
                    <span>{item.label}</span>
                  </div>
                ) : item.kind === "system" ? (
                  <div className="chat-system" key={item.key}>
                    {item.text}
                  </div>
                ) : (
                  <ChatBubble key={item.key} message={item.message} />
                ),
              )}
              <div ref={bottomRef} />
            </div>
          </>
        )}
      </div>

      {showFollowUpBar && (
        <div className="chat-followup-bar">
          <div className="chat-followup-head">
            <span className="chat-followup-title-wrap">
              <span className="chat-followup-title">跟进话术</span>
              {draftSource && !draftLoading && (
                <>
                  <Tag
                    color={draftSource === "ai" ? "purple" : "default"}
                    style={{ margin: 0, fontSize: 11, lineHeight: "18px" }}
                  >
                    {draftSource === "ai" ? "AI 起草" : "本地模板"}
                  </Tag>
                  {activeStyle && (
                    <Button
                      size="small"
                      type="link"
                      icon={<ReloadOutlined />}
                      onClick={() => requestGenerateDraft(activeStyle)}
                      style={{ padding: "0 4px", height: 20, fontSize: 12 }}
                    >
                      换一版
                    </Button>
                  )}
                </>
              )}
            </span>
            <div className="chat-followup-pills">
              {FOLLOW_UP_STYLES.map((styleOpt) => (
                <button
                  key={styleOpt.key}
                  type="button"
                  className={`chat-followup-pill${activeStyle === styleOpt.key ? " is-active" : ""}`}
                  disabled={draftLoading}
                  onClick={() => requestGenerateDraft(styleOpt.key)}
                >
                  {draftLoading && activeStyle === styleOpt.key && (
                    <LoadingOutlined style={{ fontSize: 11 }} />
                  )}
                  <span>{styleOpt.label}</span>
                </button>
              ))}
            </div>
          </div>

          <Input.TextArea
            size="small"
            autoSize={{ minRows: 2, maxRows: 5 }}
            placeholder="选择上方场景生成话术，或直接输入"
            value={draftText}
            onChange={(event) => {
              const nextValue = event.target.value;
              setDraftText(nextValue);
              setDraftDirty(Boolean(nextValue.trim()));
              if (!nextValue.trim()) {
                setDraftSource(null);
                setPendingOverwriteStyle(null);
              }
            }}
          />

          {pendingOverwriteStyle !== null && (
            <div className="chat-followup-inline-cue">
              <span>
                {pendingOverwriteStyle === activeStyle
                  ? "已编辑当前草稿，重新生成将覆盖内容"
                  : `已编辑当前草稿，切换为「${FOLLOW_UP_STYLES.find((opt) => opt.key === pendingOverwriteStyle)?.label ?? ""}」将覆盖内容`}
              </span>
              <div className="chat-followup-inline-cue-actions">
                <Button
                  size="small"
                  type="primary"
                  onClick={() => void handleGenerateDraft(pendingOverwriteStyle)}
                >
                  确认覆盖
                </Button>
                <Button size="small" onClick={() => setPendingOverwriteStyle(null)}>
                  保留编辑
                </Button>
              </div>
            </div>
          )}

          {stageCue !== null && (
            <div className="chat-followup-inline-cue">
              <span>已复制话术，是否同步更新进度？</span>
              <div className="chat-followup-inline-cue-actions">
                <Button
                  size="small"
                  type="primary"
                  loading={updatingStage}
                  onClick={() => void handleApplyStageCue()}
                >
                  {`标记为${stageCue.label}`}
                </Button>
                <Button size="small" type="text" onClick={() => setStageCue(null)}>
                  暂不
                </Button>
              </div>
            </div>
          )}

          <div className="chat-followup-actions">
            <Button
              size="small"
              type="primary"
              icon={<CopyOutlined />}
              disabled={!draftText.trim() || draftLoading}
              onClick={() => void handleCopyDraft()}
            >
              复制话术
            </Button>
            <Button
              size="small"
              icon={<LinkOutlined />}
              loading={openingSource}
              disabled={!job.source_url}
              title={job.source_url ? undefined : "该岗位暂无原平台链接"}
              onClick={() => void handleOpenSource()}
            >
              打开原平台回复
            </Button>
          </div>
        </div>
      )}
    </div>
  );
};

const ChatThreadModal = ({
  job,
  open,
  onClose,
  onJobUpdated,
}: {
  job: JobDetail & { effective_stage?: JobPipelineStage };
  open: boolean;
  onClose: () => void;
  onJobUpdated?: (updated: JobDetail) => void;
}) => {
  return (
    <Modal
      title={`${job.title} · 沟通记录`}
      open={open}
      onCancel={onClose}
      footer={null}
      width={680}
      destroyOnHidden
      styles={{ body: { padding: "12px 20px 20px" } }}
    >
      <ChatThreadPanel job={job} active={open} onJobUpdated={onJobUpdated} />
    </Modal>
  );
};

export default ChatThreadModal;
export { buildThread, isSystemMessage };
