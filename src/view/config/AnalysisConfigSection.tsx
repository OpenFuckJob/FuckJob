import { Space, Typography } from "antd";
import {
  ForwardOutlined,
  ProfileOutlined,
  RiseOutlined,
  ThunderboltOutlined,
} from "@ant-design/icons";
import {
  DEFAULT_HIGH_MATCH_SCORE,
  DEFAULT_MAX_ANALYSIS_PER_TASK,
  MAX_ANALYSIS_PER_TASK,
  MIN_HIGH_MATCH_SCORE,
  type AnalysisConfig,
  type AnalysisTrigger,
} from "@/types/app-config";
import { AiFeatureGate } from "@/components/AiFeatureGate";
import { RadioCardGroup } from "@/components/RadioCardGroup";
import {
  SettingGroup,
  SettingSlider,
  SettingToggle,
} from "@/components/SettingField";

const { Title, Text } = Typography;

/** 自动分析的触发时机，一次只生效一个 */
const ANALYSIS_TRIGGER_OPTIONS: Array<{
  value: AnalysisTrigger;
  label: string;
  description: string;
  needsLlm: boolean;
  recommended?: boolean;
}> = [
  {
    value: "off",
    label: "关闭自动分析",
    description: "仅在岗位详情页手动触发",
    needsLlm: false,
  },
  {
    value: "greet_sent",
    label: "打招呼发送成功后",
    description: "仅分析已投递岗位，节省额度",
    needsLlm: true,
    recommended: true,
  },
  {
    value: "filter_passed",
    label: "通过筛选规则后",
    description: "命中筛选即分析，覆盖更全",
    needsLlm: true,
  },
  {
    value: "reply_received",
    label: "收到 HR 回复后",
    description: "对方回复后触发，贴合面试准备",
    needsLlm: true,
  },
];

export interface AnalysisConfigSectionProps {
  config: AnalysisConfig;
  llmActive: boolean;
  llmConfigured: boolean;
  onOpenLlmConfig: () => void;
  onChange: (next: Partial<AnalysisConfig>) => void;
}

export function AnalysisConfigSection({
  config,
  llmActive,
  llmConfigured,
  onOpenLlmConfig,
  onChange,
}: AnalysisConfigSectionProps) {
  return (
    <Space orientation="vertical" size="large" className="w-full">
      <Title
        level={4}
        className="text-slate-900! m-0! flex items-center gap-2"
      >
        <ThunderboltOutlined className="text-sky-500" />
        岗位分析
      </Title>

      <AiFeatureGate
        active={llmActive}
        configured={llmConfigured}
        onConfigure={onOpenLlmConfig}
      >
        <></>
      </AiFeatureGate>

      <div className="rounded-2xl border border-slate-200/80 bg-white/85 p-6 space-y-5">
        <Text className="text-slate-900 font-bold block">分析时机</Text>

        <RadioCardGroup
          ariaLabel="分析时机"
          value={config.trigger}
          options={ANALYSIS_TRIGGER_OPTIONS.map((option) => ({
            ...option,
            disabled: option.needsLlm && !llmActive,
          }))}
          onChange={(trigger) => onChange({ trigger })}
        />

        {!llmActive && (
          <Text className="text-slate-400 text-xs block">
            自动分析需先启用模型服务
          </Text>
        )}
      </div>

      {config.trigger !== "off" && (
        <div className="rounded-2xl border border-slate-200/80 bg-white/85 p-6 space-y-4">
          <Text className="text-slate-900 font-bold block">额度限制</Text>

          <SettingGroup>
            <SettingToggle
              icon={<ForwardOutlined />}
              title="跳过已分析岗位"
              checked={config.skip_analyzed}
              onChange={(value) => onChange({ skip_analyzed: value })}
            />
            <SettingSlider
              icon={<ProfileOutlined />}
              title="单次任务分析上限"
              min={0}
              max={MAX_ANALYSIS_PER_TASK}
              sliderMax={100}
              step={5}
              fallback={DEFAULT_MAX_ANALYSIS_PER_TASK}
              value={config.max_per_task}
              unit="个岗位"
              valueLabel={(value) => (value === 0 ? "不限制" : null)}
              onChange={(value) => onChange({ max_per_task: value })}
            />
          </SettingGroup>
        </div>
      )}

      <div className="rounded-2xl border border-slate-200/80 bg-white/85 p-6 space-y-4">
        <Text className="text-slate-900 font-bold block">高匹配口径</Text>

        <SettingGroup>
          <SettingSlider
            icon={<RiseOutlined />}
            title="高匹配分数线"
            min={MIN_HIGH_MATCH_SCORE}
            max={100}
            fallback={DEFAULT_HIGH_MATCH_SCORE}
            value={config.high_match_score}
            unit="分"
            onChange={(value) => onChange({ high_match_score: value })}
          />
        </SettingGroup>
      </div>
    </Space>
  );
}
