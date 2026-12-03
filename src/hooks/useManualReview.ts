import { useCallback, useEffect, useState } from "react";
import { App as AntdApp } from "antd";
import type { MessageInstance } from "antd/es/message/interface";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { CommandResult } from "@/types/command";
import { commandErrorMessage } from "@/types/command";
import type { ManualReviewRecord } from "@/types/manual-review";

const REFRESH_INTERVAL_MS = 30_000;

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
    try {
      const result = await invoke<CommandResult<ManualReviewRecord[]>>("manual_review_list");
      if (result.success && result.data) {
        setRecords(result.data);
      }
    } catch (error) {
      // 列表拉取失败不打扰用户：下一次轮询多半就好了，弹窗反而更烦
      console.error("拉取待人工处理列表失败", error);
    } finally {
      setLoading(false);
    }
  }, [enabled]);

  useEffect(() => {
    if (!enabled) return;
    void refresh();
    const timer = setInterval(() => void refresh(), REFRESH_INTERVAL_MS);
    const unsubscribe = listen("job-data-changed", () => void refresh()).catch(() => null);
    return () => {
      clearInterval(timer);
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
