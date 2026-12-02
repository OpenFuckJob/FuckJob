import assert from "node:assert/strict";
import test from "node:test";
import { resolve } from "node:path";
import {
  evaluateScanResults,
  scanDirectory,
  scanSourceText,
} from "./check-clean-ui-copy.mjs";

const REPO_ROOT = resolve(import.meta.dirname, "..");

test("Case 1 (Rule 1 & placeholder): rejects parenthetical labels, titles, placeholders, and ternary branches", () => {
  const source = `
    import { Form, Input, Typography } from "antd";
    export function Demo({ ok }: { ok: boolean }) {
      return (
        <div>
          <Form.Item label="接口地址 (Base URL)">
            <Input placeholder="例如：本周四 14:30 一面（腾讯会议）" />
          </Form.Item>
          <Typography.Title>默认模型（日常摘要）</Typography.Title>
          <span>{ok ? "默认模型（日常摘要）" : "备用"}</span>
        </div>
      );
    }
  `;
  const res = scanSourceText(source, "src/view/Demo.tsx");
  assert.equal(res.violations.length >= 4, true, `Expected >=4 violations, got ${res.violations.length}`);
  const texts = res.violations.map((v) => v.text);
  assert.ok(texts.includes("接口地址 (Base URL)"));
  assert.ok(texts.includes("例如：本周四 14:30 一面（腾讯会议）"));
  assert.ok(texts.includes("默认模型（日常摘要）"));
  assert.ok(res.violations.some((v) => v.rule === "rule1"));
});

test("Case 2 (Rule 5 Template & JSX Concatenation): rejects parenthesized counts in templates, literals, and JSX", () => {
  const safetySource = `
    export function describeSafetySummary(preset: { label: string; dailyLimit: number }, custom: boolean) {
      if (!custom) return \`\${preset.label}（\${preset.dailyLimit}/天）\`;
      return "自定义节奏（不限日额）";
    }
  `;
  const safetyRes = scanSourceText(safetySource, "src/lib/safety-presets.ts");
  assert.ok(safetyRes.violations.some((v) => v.rule === "rule5" && v.text === "X（X/天）"));
  assert.ok(
    safetyRes.violations.some((v) => v.rule === "rule5" && v.text === "自定义节奏（不限日额）"),
  );

  const jsxSource = `
    import { Typography } from "antd";
    export function CountBadge({ count }: { count: number }) {
      return <Typography.Text>模型服务（{count}）</Typography.Text>;
    }
  `;
  const jsxRes = scanSourceText(jsxSource, "src/view/CountBadge.tsx");
  assert.ok(jsxRes.violations.some((v) => v.rule === "rule5" && v.text === "模型服务（X）"));
});

test("Case 3 (Rule 3 un-suppressible & imperative calls): rejects Modal/message/Popconfirm/Table and ignores allow pragma for Rule 3", () => {
  const source = `
    import { Modal, Popconfirm, Table, message } from "antd";
    export function Actions() {
      const [messageApi] = message.useMessage();
      const columns = [{ title: "状态 (Status)", dataIndex: "status" }];
      const onConfirm = () => {
        // clean-ui-copy-allow: test
        Modal.confirm({ title: "确认", content: "私钥采用 0600 权限" });
        messageApi.error("SHA256 校验失败");
      };
      return (
        <div>
          <Popconfirm title="清理（含本地）" onConfirm={onConfirm}>
            <button type="button">清理</button>
          </Popconfirm>
          <Table columns={columns} />
        </div>
      );
    }
  `;
  const res = scanSourceText(source, "src/view/Actions.tsx");
  assert.equal(res.allowPragmaCount, 1);
  // Rule 3 cannot be suppressed even with clean-ui-copy-allow
  assert.ok(
    res.violations.some((v) => v.rule === "rule3" && v.text.includes("0600 权限")),
    "0600 权限 must remain unsuppressed",
  );
  assert.ok(
    res.violations.some((v) => v.rule === "rule3" && v.text.includes("SHA256 校验")),
    "SHA256 校验 must be flagged",
  );
  assert.ok(res.violations.some((v) => v.text === "清理（含本地）"));
  assert.ok(res.violations.some((v) => v.text === "状态 (Status)"));
});

test("Case 4 (Rule 2 SettingToggle.description & Pragma Gate): rejects redundant static SettingToggle descriptions and non-zero allowPragmaCount", () => {
  const settingSource = `
    import { SettingToggle } from "@/components/SettingField";
    export function Settings() {
      return <SettingToggle title="自动保存" description="开启后将自动保存您的配置" checked={true} onChange={() => {}} />;
    }
  `;
  const res = scanSourceText(settingSource, "src/view/config/Settings.tsx");
  assert.ok(
    res.violations.some((v) => v.rule === "rule2" && v.text === "开启后将自动保存您的配置"),
  );

  // Even if a non-Rule-3 violation is suppressed by pragma, CI gate fails because allowPragmaCount > 0
  const suppressedSource = `
    import { Form } from "antd";
    export function Suppressed() {
      // clean-ui-copy-allow: temporary
      return <Form.Item label="默认模型（日常摘要）"><input /></Form.Item>;
    }
  `;
  const supRes = scanSourceText(suppressedSource, "src/view/Suppressed.tsx");
  assert.equal(supRes.violations.length, 0);
  assert.equal(supRes.allowPragmaCount, 1);
  const gate = evaluateScanResults([supRes], { maxAllowPragmas: 0 });
  assert.equal(gate.ok, false);
  assert.equal(gate.allowPragmaCount, 1);
});

test("Case 5 (Valid Exemptions): accepts dot separators, dynamic secondary status, tooltip hints, aria-label, regex, comments, and follow-up drafts", () => {
  const validView = `
    import { Input, Typography } from "antd";
    export function CleanView({ count, time, title }: { count: number; time: string; title: string }) {
      // 允许注释里出现（说明）和 0600 权限
      const cleanSummary = "自定义节奏 · 40/天";
      const sanitized = time.replace(/[（(]/g, "");
      return (
        <div>
          <span>模型服务 · {count}</span>
          <Typography.Text type="secondary">上次检查 {sanitized}</Typography.Text>
          <Input
            aria-label={\`\${title}（输入数值）\`}
            placeholder="例如：本周四 14:30 一面"
            title="支持逗号分隔多个词（如外包、驻场）"
          />
          <span>{cleanSummary}</span>
        </div>
      );
    }
  `;
  const viewRes = scanSourceText(validView, "src/view/CleanView.tsx");
  assert.deepEqual(viewRes.violations, []);
  assert.equal(viewRes.allowPragmaCount, 0);

  const followUpSource = `
    export const FOLLOW_UP_STYLES = [
      {
        key: "confirm_interview",
        label: "确认面试",
        buildDraft: (job: { interview_at?: string }) => {
          const hint = job.interview_at ? \`（目前记录的时间为 \${job.interview_at}）\` : "";
          return \`您好，确认面试\${hint}\`;
        },
      },
    ];
    export function buildLocalFollowUpDraft() {
      return "您好（测试模板）";
    }
    export function buildBackendFallbackDraft() {
      return "您好（后端模板）";
    }
  `;
  const followRes = scanSourceText(followUpSource, "src/lib/follow-up.ts");
  assert.deepEqual(followRes.violations, []);
});

test("Case 6 (Reconciled Rule 2/4 Scoping & Destructured Text): accepts conditional setup-guard and Empty, rejects paired static Switch subtitle", () => {
  const allowedSource = `
    import { Empty, Segmented, Typography } from "antd";
    const { Text } = Typography;
    export function AllowedView({ needsAi }: { needsAi: boolean }) {
      return (
        <div>
          <Segmented options={[]} />
          {needsAi ? (
            <Text type="secondary">需先在下方「AI 模型」完成配置</Text>
          ) : null}
          <Empty description={<Text type="secondary">没有需要你接手的会话</Text>} />
        </div>
      );
    }
  `;
  const allowedRes = scanSourceText(allowedSource, "src/view/config/AllowedView.tsx");
  assert.deepEqual(allowedRes.violations, []);

  const badSource = `
    import { Switch, Typography } from "antd";
    const { Text: HintText } = Typography;
    export function BadView() {
      return (
        <div>
          <Switch checked={true} onChange={() => {}} />
          <HintText type="secondary">开启后将自动保存</HintText>
        </div>
      );
    }
  `;
  const badRes = scanSourceText(badSource, "src/view/config/BadView.tsx");
  assert.ok(badRes.violations.some((v) => v.rule === "rule2" && v.text === "开启后将自动保存"));
});

test("Real repository src/ passes Clean UI Copy Rules 1-5 with 0 violations and allowPragmaCount === 0 (T1-CF21-05)", async () => {
  const summary = await scanDirectory(REPO_ROOT);
  assert.equal(summary.allowPragmaCount, 0);
  assert.deepEqual(summary.violations, []);
  assert.equal(summary.ok, true);
  assert.ok(summary.scannedFiles >= 50);
});

test("Case 7 (Cartesian +, split JSX ternary, Typography alias, and local const variables): catches bypasses without shadowing false positives", () => {
  const source = `
    import { Form, Switch, Typography } from "antd";
    const Typo = Typography;
    const { Text: Hint } = Typo;
    const lbl = "接口地址 (Base URL)";
    export function BypassProbes({ ok, count }: { ok: boolean; count: number }) {
      return (
        <div>
          <Typography.Text title={(ok ? "模型服务" : "备用服务（摘要）") + count} />
          <Typography.Text>{ok ? "模型服务（" : "备用服务（"}{count}）</Typography.Text>
          <Form.Item label={lbl}>
            <Switch checked={true} onChange={() => {}} />
            <Hint type="secondary">开启后将自动保存</Hint>
          </Form.Item>
        </div>
      );
    }
    export function ShadowedParam({ lbl }: { lbl: string }) {
      return <Form.Item label={lbl}><input /></Form.Item>;
    }
  `;
  const res = scanSourceText(source, "src/view/BypassProbes.tsx");
  const texts = res.violations.map((v) => v.text);
  assert.ok(texts.includes("备用服务（摘要）X"), `Expected 2nd ternary branch in +, got ${JSON.stringify(texts)}`);
  assert.ok(texts.includes("模型服务（X）"), `Expected combined JSX branch 1, got ${JSON.stringify(texts)}`);
  assert.ok(texts.includes("备用服务（X）"), `Expected combined JSX branch 2, got ${JSON.stringify(texts)}`);
  assert.ok(texts.includes("接口地址 (Base URL)"), `Expected local const label, got ${JSON.stringify(texts)}`);
  assert.ok(
    res.violations.some((v) => v.rule === "rule2" && v.text === "开启后将自动保存"),
    "Expected aliased Typo.Text Rule 2 violation",
  );
  // ShadowedParam line 19 should NOT be flagged
  assert.equal(
    res.violations.some((v) => v.line >= 18),
    false,
    `ShadowedParam must not produce false positive: ${JSON.stringify(res.violations)}`,
  );
});

test("Case 8 (Challenge 3 nested-ternary TemplateExpression + trailing JSX child): catches Cartesian template splits without false positives", () => {
  const badSource = `
    import { Typography } from "antd";
    export function TemplateBypass({ ok, count }: { ok: boolean; count: number }) {
      return (
        <div>
          <Typography.Text>{\`\${ok ? "模型服务（" : "备用服务（"}\${count}\`}）</Typography.Text>
          <Typography.Text title={\`\${ok ? "模型服务" : "备用服务（摘要）"}\${count}\`} />
        </div>
      );
    }
  `;
  const badRes = scanSourceText(badSource, "src/view/TemplateBypass.tsx");
  const texts = badRes.violations.map((v) => v.text);
  assert.ok(texts.includes("模型服务（X）"), `Expected 模型服务（X）, got ${JSON.stringify(texts)}`);
  assert.ok(texts.includes("备用服务（X）"), `Expected 备用服务（X）, got ${JSON.stringify(texts)}`);
  assert.ok(texts.includes("备用服务（摘要）X"), `Expected 备用服务（摘要）X, got ${JSON.stringify(texts)}`);

  const cleanSource = `
    import { Typography } from "antd";
    export function CleanTemplate({ ok, count }: { ok: boolean; count: number }) {
      return <Typography.Text>{\`\${ok ? "模型服务" : "备用服务"} · \${count}\`}</Typography.Text>;
    }
  `;
  const cleanRes = scanSourceText(cleanSource, "src/view/CleanTemplate.tsx");
  assert.deepEqual(cleanRes.violations, []);
});
