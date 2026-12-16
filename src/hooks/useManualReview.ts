import { useCallback, useEffect, useRef, useState } from "react";
import { App as AntdApp } from "antd";
import type { MessageInstance } from "antd/es/message/interface";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { CommandResult } from "@/types/command";
import { commandErrorMessage } from "@/types/command";
import type { ManualReviewRecord } from "@/types/manual-review";

const REFRESH_INTERVAL_MS = 30_000;

function areManualReviewListsEqual(
  prev: ManualReviewRecord[],
  next: ManualReviewRecord[],
): boolean {
  if (prev === next) return true;
  if (prev.length !== next.length) return false;
  for (let i = 0; i < prev.length; i += 1) {
    const a = prev[i];
    const b = next[i];
    if (a === b) continue;
    if (
      a.id !== b.id ||
      a.platform !== b.platform ||
      a.conversation_id !== b.conversation_id ||
      a.job_id !== b.job_id ||
      a.job_name !== b.job_name ||
      a.company_name !== b.company_name ||
      a.reason !== b.reason ||
      a.detail !== b.detail ||
      a.last_message !== b.last_message ||
      a.hit_count !== b.hit_count ||
      a.updated_at !== b.updated_at
    ) {
      return false;
    }
  }
  return true;
}

/**
 * 待人工处理的会话数据源。
 *
 * 单独抽成 hook 是因为它有两个消费方：工作台顶部的统计磁贴只要一个数字，
 * 抽屉才需要完整列表。同时将其独立于抽屉组件文件外，保证抽屉可真正按需拆包。
 */
export function useManualReview(enabled = true, messageApi?: MessageInstance) {
  const [records, setRecords] = useState<ManualReviewRecord[]>([]);
  const [loading, setLoading] = useState(enabled);
  const { message: appMessage } = AntdApp.useApp();
  const refreshSeqRef = useRef(0);

  const reportError = useCallback(
    (content: string) => {
      if (typeof messageApi?.error === "function") {
        messageApi.error(content);
      } else if (typeof appMessage?.error === "function") {
        appMessage.error(content);
      } else {
        console.error(content);
      }
    },
    [appMessage, messageApi],
  );

  const refresh = useCallback(async () => {
    if (!enabled) return;
    const seq = ++refreshSeqRef.current;
    try {
      const result = await invoke<CommandResult<ManualReviewRecord[]>>("manual_review_list");
      if (seq !== refreshSeqRef.current) return;
      if (result.success && result.data) {
        const nextData = result.data;
        setRecords((prev) => (areManualReviewListsEqual(prev, nextData) ? prev : nextData));
      }
    } catch (error) {
      // 列表拉取失败不打扰用户：下一次轮询多半就好了，弹窗反而更烦
      console.error("拉取待人工处理列表失败", error);
    } finally {
      if (seq === refreshSeqRef.current) {
        setLoading(false);
      }
    }
  }, [enabled]);

  useEffect(() => {
    if (!enabled) return;
    let timer: ReturnType<typeof setInterval> | undefined;
    const stopTimer = () => {
      if (timer !== undefined) {
        clearInterval(timer);
        timer = undefined;
      }
    };
    const startTimer = () => {
      stopTimer();
      if (document.hidden) return;
      timer = setInterval(() => {
        if (!document.hidden) {
          void refresh();
        }
      }, REFRESH_INTERVAL_MS);
    };
    const handleVisibility = () => {
      if (document.hidden) {
        stopTimer();
      } else {
        void refresh();
        startTimer();
      }
    };

    if (!document.hidden) {
      void refresh();
      startTimer();
    }
    const unsubscribe = listen("job-data-changed", () => {
      if (!document.hidden) {
        void refresh();
      }
    }).catch(() => null);
    document.addEventListener("visibilitychange", handleVisibility);
    return () => {
      stopTimer();
      document.removeEventListener("visibilitychange", handleVisibility);
      void unsubscribe.then((unlisten) => unlisten?.());
    };
  }, [enabled, refresh]);

  const resolve = useCallback(
    async (record: ManualReviewRecord) => {
      try {
        const result = await invoke<CommandResult<null>>("manual_review_resolve", {
          platform: record.platform,
          conversationId: record.conversation_id,
        });
        if (!result.success) {
          reportError(commandErrorMessage(result.error, "标记失败"));
          return;
        }
        setRecords((current) => current.filter((item) => item.id !== record.id));
      } catch (error) {
        reportError(`标记失败：${error}`);
      }
    },
    [reportError],
  );

  const clear = useCallback(async () => {
    try {
      const result = await invoke<CommandResult<null>>("manual_review_clear");
      if (!result.success) {
        reportError(commandErrorMessage(result.error, "清空失败"));
        return;
      }
      setRecords([]);
    } catch (error) {
      reportError(`清空失败：${error instanceof Error ? error.message : String(error)}`);
    }
  }, [reportError]);

  return { records, loading, refresh, resolve, clear };
}
