import { useCallback, useEffect, useRef } from "react";
import { Button, Drawer, Empty, Modal, Popconfirm, Space, Tag, Tooltip, Typography, message } from "antd";
import { ExclamationCircleOutlined } from "@ant-design/icons";
import { invoke } from "@tauri-apps/api/core";
import type { CommandResult } from "../../types/command";
import { commandErrorMessage } from "../../types/command";
import type { ManualReviewRecord } from "../../types/manual-review";
import {
  MANUAL_REVIEW_REASON_COLORS,
  MANUAL_REVIEW_REASON_LABELS,
  formatRelativeTime,
} from "../../types/manual-review";

interface Props {
  open: boolean;
  onClose: () => void;
  records: ManualReviewRecord[];
  loading: boolean;
  onResolve: (record: ManualReviewRecord) => void;
  onClear: () => void;
  onRefresh?: () => void;
  /** 跳到该岗位的会话记录。岗位归属缺失的条目跳不了，入口会隐藏 */
  onOpenConversation?: (jobId: string) => void;
}

/**
 * 待人工处理的会话。
 *
 * 存在的理由：点开会话就会让它变成已读，但 AI 未必会回。轮询模式下用户不会
 * 盯着日志，那些「读了却没回」的消息会静默消失，手机上连未读红点都没有。
 * 这里是它们唯一的出口。
 */
export default function ManualReviewDrawer({
  open,
  onClose,
  records,
  loading,
  onResolve,
  onClear,
  onRefresh,
  onOpenConversation,
}: Props) {
  const [messageApi, messageContextHolder] = message.useMessage();
  const [modalApi, modalContextHolder] = Modal.useModal();
  const prevOpenRef = useRef(false);
  useEffect(() => {
    if (open && !prevOpenRef.current) {
      onRefresh?.();
    }
    prevOpenRef.current = open;
  }, [open, onRefresh]);
  const resolveDelivery = async (record: ManualReviewRecord, delivered: boolean) => {
    try {
      const result = await invoke<CommandResult<unknown>>("job51_resolve_delivery", { id: record.job_id, delivered });
      if (!result.success) { messageApi.error(commandErrorMessage(result.error, "更新投递状态失败")); return; }
      onResolve(record);
    } catch (error) { messageApi.error(String(error)); }
  };
  const confirmClear = useCallback(() => {
    modalApi.confirm({
      title: "清空待处理列表",
      icon: <ExclamationCircleOutlined />,
      content: `将移除全部 ${records.length} 条提醒。51job结果未确认的岗位仍会暂停自动重投，可在岗位详情中确认结果或允许重试。`,
      okText: "清空",
      okButtonProps: { danger: true },
      cancelText: "取消",
      onOk: onClear,
    });
  }, [modalApi, onClear, records.length]);

  return (
    <>
      {messageContextHolder}
      {modalContextHolder}
      <Drawer
        title="待你处理"
        size={480}
        open={open}
        onClose={onClose}
        destroyOnHidden
        extra={
          records.length > 0 ? (
            <Button size="small" type="text" danger onClick={confirmClear}>
              清空
            </Button>
          ) : null
        }
      >
        {records.length === 0 ? (
          <Empty
            image={Empty.PRESENTED_IMAGE_SIMPLE}
            description={
              <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                {loading
                  ? "加载中"
                  : "没有需要你接手的会话。AI 读了消息却决定不回时，会把会话放到这里，不会让它悄悄过去"}
              </Typography.Text>
            }
          />
        ) : (
          <ul
            style={{
              listStyle: "none",
              margin: 0,
              padding: 0,
              display: "flex",
              flexDirection: "column",
            }}
          >
            {records.map((record, idx) => (
              <li
                key={record.id}
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  alignItems: "flex-start",
                  gap: 12,
                  padding: "12px 0",
                  borderBottom: idx < records.length - 1 ? "1px solid var(--of-border)" : undefined,
                }}
              >
                <div style={{ minWidth: 0, flex: 1 }}>
                  <Space size={8} wrap>
                    <Tag
                      color={MANUAL_REVIEW_REASON_COLORS[record.reason]}
                      style={{ marginInlineEnd: 0 }}
                    >
                      {MANUAL_REVIEW_REASON_LABELS[record.reason]}
                    </Tag>
                    <Typography.Text strong style={{ fontSize: 13 }}>
                      {record.job_name || "未识别岗位"}
                    </Typography.Text>
                    {record.company_name ? (
                      <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                        {record.company_name}
                      </Typography.Text>
                    ) : null}
                    {record.hit_count > 1 ? (
                      <Tooltip title="该会话反复触发，对方可能一直在等回复">
                        <Tag style={{ marginInlineEnd: 0 }}>{record.hit_count} 次</Tag>
                      </Tooltip>
                    ) : null}
                  </Space>
                  <Space
                    orientation="vertical"
                    size={2}
                    style={{ width: "100%", marginTop: 6 }}
                  >
                    <Typography.Text style={{ fontSize: 12 }}>{record.detail}</Typography.Text>
                    {record.last_message ? (
                      <Typography.Text type="secondary" style={{ fontSize: 12 }}>
                        对方：{record.last_message}
                      </Typography.Text>
                    ) : null}
                    <Typography.Text type="secondary" style={{ fontSize: 11 }}>
                      {formatRelativeTime(record.updated_at)}
                    </Typography.Text>
                  </Space>
                </div>
                <Space size={4} wrap style={{ flexShrink: 0 }}>
                  {record.platform === "51job" && record.job_id ? (
                    <>
                      <Button
                        size="small"
                        type="link"
                        onClick={() =>
                          void invoke<CommandResult<void>>("job_open_source", {
                            id: record.job_id,
                          })
                            .then((result) => {
                              if (!result.success) {
                                messageApi.error(
                                  commandErrorMessage(result.error, "打开原始JD失败"),
                                );
                              }
                            })
                            .catch((error) => messageApi.error(String(error)))
                        }
                      >
                        原始 JD
                      </Button>
                      <Popconfirm
                        title="已在51job核实投递成功？"
                        onConfirm={() => void resolveDelivery(record, true)}
                      >
                        <Button size="small" type="link">
                          确认已投递
                        </Button>
                      </Popconfirm>
                      <Popconfirm
                        title="允许下次任务重新投递？"
                        description="此前提交结果未确认，重新投递可能重复申请。"
                        onConfirm={() => void resolveDelivery(record, false)}
                      >
                        <Button size="small" type="link">
                          允许重试
                        </Button>
                      </Popconfirm>
                    </>
                  ) : null}
                  {record.platform !== "51job" && record.job_id && onOpenConversation ? (
                    <Button
                      size="small"
                      type="link"
                      onClick={() => onOpenConversation(record.job_id)}
                    >
                      查看会话
                    </Button>
                  ) : null}
                  {record.platform === "51job" && record.job_id ? null : (
                    <Button size="small" type="link" onClick={() => onResolve(record)}>
                      已处理
                    </Button>
                  )}
                </Space>
              </li>
            ))}
          </ul>
        )}
      </Drawer>
    </>
  );
}
