import { Button, Input, Select } from "antd";
import {
  DeleteOutlined,
  DownloadOutlined,
  LinkOutlined,
  PlusOutlined,
} from "@ant-design/icons";
import { isSafeExternalUrl } from "../../lib/external-link";
import { parseInterviewDateTime } from "../../lib/ics";
import type { InterviewRound } from "../../types/job-detail";

const ROUND_NAME_OPTIONS: Array<{ value: string; label: string }> = [
  { value: "一面", label: "一面" },
  { value: "二面", label: "二面" },
  { value: "HR 面", label: "HR 面" },
  { value: "终面", label: "终面" },
];

const ROUND_OUTCOME_OPTIONS: Array<{ value: string; label: string }> = [
  { value: "scheduled", label: "待进行" },
  { value: "passed", label: "通过" },
  { value: "rejected", label: "未通过" },
  { value: "pending", label: "待定" },
];

export interface InterviewRoundsEditorProps {
  rounds: InterviewRound[];
  onAddRound: () => void;
  onUpdateRound: (roundId: string, patch: Partial<InterviewRound>) => void;
  onDeleteRound: (roundId: string) => void;
  onExportRoundIcs: (round: InterviewRound) => void | Promise<void>;
  onOpenMeetingLink: (url: string) => void | Promise<void>;
}

export function InterviewRoundsEditor({
  rounds,
  onAddRound,
  onUpdateRound,
  onDeleteRound,
  onExportRoundIcs,
  onOpenMeetingLink,
}: InterviewRoundsEditorProps) {
  return (
    <div className="brief-rounds">
      <div className="brief-subblock-head">
        <span className="brief-subblock-title">
          {rounds.length > 0 ? `面试轮次 · ${rounds.length}` : "面试轮次"}
        </span>
        <Button
          size="small"
          type="link"
          icon={<PlusOutlined />}
          onClick={onAddRound}
          style={{ padding: "0 4px", height: 22, fontSize: 12 }}
        >
          添加面试轮次
        </Button>
      </div>
      {rounds.length > 0 && (
        <div className="brief-rounds-list">
          {rounds.map((round) => {
            const linkValid = Boolean(
              round.meeting_link && isSafeExternalUrl(round.meeting_link),
            );
            const roundParsed = parseInterviewDateTime(round.scheduled_at);
            return (
              <div className="brief-round-card" key={round.id}>
                <div className="brief-round-row">
                  <Select
                    size="small"
                    aria-label="轮次"
                    style={{ width: 92 }}
                    value={round.round_name}
                    options={ROUND_NAME_OPTIONS}
                    onChange={(val) => onUpdateRound(round.id, { round_name: val })}
                  />
                  <Select
                    size="small"
                    aria-label="结果"
                    style={{ width: 92 }}
                    value={round.outcome ?? "scheduled"}
                    options={ROUND_OUTCOME_OPTIONS}
                    onChange={(val) => onUpdateRound(round.id, { outcome: val })}
                  />
                  <Input
                    size="small"
                    aria-label="轮次时间"
                    placeholder="面试时间"
                    style={{ flex: 1, minWidth: 120 }}
                    value={round.scheduled_at ?? ""}
                    onChange={(event) =>
                      onUpdateRound(round.id, { scheduled_at: event.target.value })
                    }
                  />
                  {roundParsed && (
                    <Button
                      size="small"
                      type="text"
                      icon={<DownloadOutlined />}
                      title="导出本轮日程"
                      aria-label="导出本轮日程"
                      onClick={() => void onExportRoundIcs(round)}
                    />
                  )}
                  <Button
                    size="small"
                    type="text"
                    danger
                    icon={<DeleteOutlined />}
                    aria-label="删除轮次"
                    onClick={() => onDeleteRound(round.id)}
                  />
                </div>
                <div className="brief-round-row">
                  <Input
                    size="small"
                    aria-label="面试官"
                    placeholder="面试官"
                    style={{ width: 132 }}
                    value={round.interviewer ?? ""}
                    onChange={(event) =>
                      onUpdateRound(round.id, { interviewer: event.target.value })
                    }
                  />
                  <Input
                    size="small"
                    aria-label="会议链接"
                    placeholder="会议链接"
                    style={{ flex: 1, minWidth: 140 }}
                    value={round.meeting_link ?? ""}
                    onChange={(event) =>
                      onUpdateRound(round.id, { meeting_link: event.target.value })
                    }
                  />
                  {linkValid && (
                    <Button
                      size="small"
                      type="link"
                      icon={<LinkOutlined />}
                      aria-label="进入会议"
                      onClick={() => void onOpenMeetingLink(round.meeting_link!)}
                      style={{ padding: "0 4px" }}
                    >
                      进入会议
                    </Button>
                  )}
                </div>
                <Input.TextArea
                  size="small"
                  aria-label="轮次复盘"
                  autoSize={{ minRows: 1, maxRows: 4 }}
                  placeholder="记录本轮考察点与复盘"
                  value={round.notes ?? ""}
                  onChange={(event) =>
                    onUpdateRound(round.id, { notes: event.target.value })
                  }
                />
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

export default InterviewRoundsEditor;
