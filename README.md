<div align="center">
  <img src="public/offerflow.svg" alt="OfferFlow Logo" width="76" height="76" />
  <h1>OfferFlow (FuckJob)</h1>
  <p><strong>本地优先的开源跨平台求职自动化与全链路 CRM 桌面助手</strong></p>
  <p>
    <a href="https://github.com/OpenFuckJob/FuckJob/releases/latest">
      <img src="https://img.shields.io/github/v/release/OpenFuckJob/FuckJob?label=Release&color=4f46e5" alt="Latest Release" />
    </a>
    <a href="https://github.com/OpenFuckJob/FuckJob/blob/master/LICENSE">
      <img src="https://img.shields.io/badge/License-Apache%202.0-blue.svg" alt="Apache 2.0 License" />
    </a>
    <img src="https://img.shields.io/badge/Platform-macOS%20%7C%20Windows-10b981.svg" alt="macOS and Windows" />
    <img src="https://img.shields.io/badge/Stack-Tauri%202%20%2B%20Rust%20%2B%20React%2019-0ea5e9.svg" alt="Tauri 2 + Rust + React 19" />
  </p>
</div>

**OfferFlow**（原名 FuckJob）是一款基于 [Tauri 2](https://tauri.app/)、Rust 与 React 19 构建的跨平台桌面应用，覆盖 **BOSS 直聘、猎聘、前程无忧（51job）** 三大招聘平台。它坚持**完全本地运行、无云端账号、无遥测上报**，将「安全防封自动投递 → 行动优先求职看板 → 多轮面试日程与冲突预警 → AI 面试分析与 Offer 谈薪决策」整合在同一套本地优先工作流中。

---

## 界面预览

### 1. 自动投递工作台
三平台状态总览、每日防封安全额度进度、晨间快捷入口（未读 / 沉默待跟进）、三盏准备灯与实时运行漏斗（含外包、薪资、排除词、AI 初筛等 8 类跳过归因），底部支持可折叠日志与重启不丢的「运行历史」。

<p align="center">
  <img src="docs/images/workspace.png" alt="OfferFlow 自动投递工作台" width="94%" />
</p>

### 2. 行动优先求职看板
按「已打招呼 / 已发简历 / HR 已回复 / 约面与面试 / Offer」分泳道治理，自动突出未读消息、沉默待跟进、AI 匹配分、自定义标签与零 LLM 外包风险提示，并支持可保存筛选视图、批量标签、键盘 `j`/`k`/`Enter` 分诊与 `⌘K` 全文检索。

<p align="center">
  <img src="docs/images/kanban.png" alt="OfferFlow 行动优先求职看板" width="94%" />
</p>

### 3. 统一面试日程与 60 分钟冲突检测
聚合所有活跃岗位的多轮面试安排（今天 / 本周 / 后续），自动识别间隔小于 60 分钟的跨岗位时间冲突并在工具栏、详情页与日程抽屉三处联动告警，支持一键打开会议链接与导出多事件批量 `.ics` 日历。

<p align="center">
  <img src="docs/images/interview-agenda.png" alt="OfferFlow 统一面试日程与冲突检测" width="94%" />
</p>

### 4. 多 Offer 对比与只读 AI 权衡 / 谈薪顾问
横向对比多份 Offer 的月薪、月数、年包、奖金/期权、签字费、通勤与截止倒计时；支持按需触发只读 AI 顾问生成综合推荐、分维度权衡、逐 Offer 优劣风险及一键复制的谈薪话术（绝不自动发送）。

<p align="center">
  <img src="docs/images/offer-advisor.png" alt="OfferFlow 多 Offer 对比与 AI 谈薪顾问" width="94%" />
</p>

### 5. 转化复盘与开场白 A/B 归因
追踪 7 / 30 天投递与回复趋势，按平台、求职方案、搜索词、薪资段及开场白 A/B 变体归因回复率与约面率，提供可一键采纳的策略调优建议，并支持一键复制 / 导出每周求职复盘 Markdown。

<p align="center">
  <img src="docs/images/conversion-insights.png" alt="OfferFlow 转化复盘与 A/B 归因" width="94%" />
</p>

### 6. 岗位检查抽屉：沟通记录与只读跟进起草
在右侧检查抽屉中支持 `‹`/`›` 键盘切岗、一站式维护阶段、自定义标签、多轮面试笔记与 Offer 方案；内置严格只读的「跟进话术」起草栏（补充亮点 / 礼貌跟进 / 确认面试 / 礼貌婉拒），支持一键复制并跳转原平台手动回复（绝不自动发送）。

<p align="center">
  <img src="docs/images/job-inspector-detail.png" alt="OfferFlow 岗位检查抽屉——沟通记录与只读跟进起草" width="94%" />
</p>

### 7. 求职设置与策略中心
支持多求职方案管理、AI 从简历一键初始化方案、反噪与外包过滤、多附件简历确定性路由、开场白 A/B 变体与只读提示词试跑演练场、模型降级链与每日 AI 预算控制。

<p align="center">
  <img src="docs/images/config-center.png" alt="OfferFlow 求职设置中心" width="94%" />
</p>

### 8. 深色主题与 `⌘K` 全局命令面板
原生支持浅色 / 深色 / 跟随系统三态主题；任意页面按 `⌘K`（Windows 为 `Ctrl+K`）即可毫秒级全文检索岗位标题、公司、备注、标签、聊天记录与面试笔记，或一键同步平台状态、切换视图与打开日程。

<p align="center">
  <img src="docs/images/dark-command-palette.png" alt="OfferFlow 深色主题与全局命令面板" width="94%" />
</p>

---

## 核心特性

### 三平台自动化与反封号护栏
- **全覆盖三平台**：支持 **BOSS 直聘**、**猎聘**、**前程无忧（51job）** 的环境预检、扫码登录、单轮/周期自动投递、零点击状态同步（BOSS/猎聘沟通列表不消红点，51job `myjob` 区分被动「已查看」与真实回复）及未读自动回复。
- **多维度轮转与反噪**：支持多关键词 × 多城市 × 多求职方案轮转；内置中文公司法定主体归一去重、跨平台同岗去重、同公司/曾婉拒公司冷却记忆、全局黑名单及**零 LLM 外包 / 劳务派遣 / OD 识别**（含 `非外包` 否定词与短词边界保护）。
- **防封与断点韧性**：每日安全上限熔断（达上限自动冻结至次日首窗口，不中断回复监控）、`code=37` 冷却降档、登录失效进入 `PausedForAuth` 扫码续跑、拟人化延迟扰动、抗 macOS 休眠墙钟调度与持久化任务运行历史。
- **多附件简历确定性路由**：按岗位标题/JD 关键词与平台零成本自动路由不同附件或在线简历，未命中时平滑回退默认简历。

### 行动优先 CRM、面试日程与导出
- **高效分诊**：支持未读优先、沉默待跟进、约面与面试、高匹配快捷聚焦，自定义标签、批量打标、批量阶段/归档与可保存筛选视图，看板支持 `j`/`k`/`Enter` 键盘分诊。
- **沉默待跟进严格只读**：超过 48 小时无回复岗位仅在本地起草破冰话术（支持 AI 或本地模板），复制后由你跳转原平台手动发送，严守零自动骚扰边界（由 AST 守卫强制保障）。
- **面试日程与多格式导出**：跨岗位 60 分钟面试时间冲突检测、多 `VEVENT` 批量 `.ics` 日历导出、单岗面试速查表、每周求职复盘 Markdown、Offer 对比 Markdown 与全量 CSV 导出。
- **桌面常驻与提醒**：系统托盘常驻、原生面试前提醒（默认提前 30 分钟）、可选晚间求职日报，以及飞书 / 企业微信 / 钉钉 / Bark / 通用 Webhook 推送（内置防 SSRF 校验）。

### 可选 AI 能力（完全透明可控）
AI 为可选增强能力，支持 **Ollama** 本地模型与 **Anthropic / DeepSeek / OpenAI（Completions & Responses）/ MiniMax / Moonshot / OpenRouter / TrustedRouter / Xiaomi MiMo / Z.ai** 及自定义兼容端点，支持主备降级链与指数退避重试：
- **一键简历初始化方案**：上传 PDF 简历自动生成目标岗位词、关键词、排除词与开场白。
- **开场白 A/B 与只读演练场**：配置页可直接用真实在库岗位试跑打招呼与回复决策（对齐生产安全闸门且账本隔离），并可在「AI 轨迹」中逐轮审查提示词与判定。
- **面试分析、冲刺包与自测模式**：生成匹配度评分、技能矩阵、简历改写 Diff、2 分钟 STAR 话术、谈薪锚点，并可在预测题中开启「自测模式」隐藏参考要点并打卡掌握进度。
- **AI Offer 权衡与谈薪顾问**：按需输出多 Offer 维度对比、风险提示与可直接复制的谈薪话术。
- **真实 Token 与费用账本**：按日、任务类型与模型统计费用，支持自定义模型单价与每日预算软暂停。

---

## 隐私优先与可审计边界

- **本地存储**：配置、岗位、聊天、分析、运行历史与备份均保存在本机 Tauri 应用目录，事务化原子写入，支持加密外全量备份与一键还原。
- **零遥测与无云端账号**：不向第三方业务服务器上报任何简历、岗位或求职进度数据。
- **凭据隔离**：模型 API Key 存储于操作系统钥匙串/凭据库（或环境变量回退），绝不写入 YAML 配置文件，日志自动脱敏。
- **自动化守卫**：内置四重静态安全与规范检查脚本，随时可在本机复验：
  - `pnpm check:network` — 校验前端零直连出站请求与严格 CSP
  - `pnpm check:readonly-followup` — AST 校验跟进起草链路严格只读、零自动发送
  - `pnpm check:ui-copy` — 校验界面文案克制规范（零违规）
  - `pnpm check:prompts` — 校验内置提示词文件全部纳入版本控制与防注入声明

更多细节请参阅 [隐私与网络边界文档](https://github.com/OpenFuckJob/FuckJob/blob/master/docs/privacy-and-network.md) 与 [模型配置文档](https://github.com/OpenFuckJob/FuckJob/blob/master/docs/model-configuration.md)。

---

## 安装与快速开始

### 直接下载安装包（推荐）
前往 [GitHub Releases](https://github.com/OpenFuckJob/FuckJob/releases/latest) 下载对应平台安装包：
- **macOS（Apple Silicon）**：`OfferFlow_<version>_aarch64.dmg`
- **macOS（Intel）**：`OfferFlow_<version>_x64.dmg`
- **Windows（x64）**：`OfferFlow_<version>_x64-setup.exe`

#### macOS 首次打开说明
由于应用尚未经 Apple 官方公证，从 Releases 下载 `.dmg` 安装到 `/Applications` 后，若系统提示「已损坏」或无法打开，请在终端执行一次移除隔离属性命令：

```bash
xattr -dr com.apple.quarantine /Applications/OfferFlow.app
```

> 自行通过 `pnpm tauri build` 构建的 `.app` 如遇同样提示，执行上述命令即可。应用内置版本检查，后续版本支持直接应用内签名更新。

### 从源码构建开发

#### 环境要求
- [Rust](https://www.rust-lang.org/)（stable）
- [Node.js](https://nodejs.org/) ≥ 22（推荐 22 LTS）
- [pnpm](https://pnpm.io/) ≥ 9
- 系统依赖：参考 [Tauri 2 前置要求](https://tauri.app/start/prerequisites/)

#### 常用命令

```bash
# 安装前端依赖
pnpm install

# 启动桌面端开发模式
pnpm tauri dev

# 构建安装包
pnpm tauri build

# 运行全量测试与静态守卫
cd src-tauri && cargo test && cd ..
pnpm test:run
pnpm test:scripts
pnpm check:network && pnpm check:readonly-followup && pnpm check:ui-copy && pnpm check:prompts
```

---

## 技术栈与目录结构

| 层级 | 技术选型 |
|---|---|
| 桌面框架 | [Tauri 2](https://tauri.app/)（原生托盘、系统通知、签名自动更新、安全外链） |
| 前端 | React 19 + TypeScript + Ant Design 6 + Tailwind CSS 4 + Vite 7 |
| 后端 | Rust（`rig` 多模型适配、`rust_drission` CDP 浏览器控制、`tokio`） |
| 质量保障 | 972 项 Rust 测试 + 536 项 Vitest/E2E 测试 + 89 项 Node 守卫与 DOM 脚本测试 |

```text
FuckJob/
├── src/                        # React 19 + TypeScript 前端
│   ├── components/             # 全局命令面板 (⌘K)、图标与通用门禁组件
│   ├── hooks/                  # 统一刷新与人工复核 Hooks
│   ├── lib/                    # 日历 .ics、反噪预设、外链校验、只读跟进、导出工具
│   ├── types/                  # 配置、岗位 CRM、分析与审计类型定义
│   └── view/
│       ├── workspace/          # 自动投递工作台、实时日志、决策审计与运行历史
│       ├── job-data/           # 行动优先看板、详情抽屉、面试日程、Offer 顾问与转化复盘
│       ├── config/             # 多方案策略、简历路由、试跑演练场与模型用量账本
│       └── onboarding/         # 首次使用引导与 AI 简历一键初始化
├── src-tauri/src/              # Rust 后端
│   ├── agent/                  # 统一 Agent Runner、内置 Prompt 与执行轨迹
│   ├── command/                # Tauri IPC 命令（含 job/{overview,search,export}、audit、data_management）
│   ├── dao/                    # 事务化本地 JsonStore 与多表 DAO
│   ├── llm/                    # Rig 多服务商接入、降级链与 Token 费用账本
│   ├── rpa/                    # BOSS / 猎聘 / 51job 自动化、零点击同步与附件路由
│   ├── task/                   # 多平台有界任务调度器与进度遥测
│   ├── reminder.rs             # 面试冲突检测、30 分钟提醒与晚间日报
│   ├── verify.rs               # 确定性筛选、公司归一与零 LLM 外包识别
│   └── tray.rs                 # 原生系统托盘与退出清理
├── docs/                       # 文档、发布说明与界面截图
└── scripts/                    # 静态守卫、版本同步与自动更新重写脚本
```

---

## 交流社区

欢迎加入交流群反馈使用问题、分享筛选策略或提出功能建议：

<p align="center">
  <img
    src="docs/images/image2.jpg"
    alt="OfferFlow QQ 交流群二维码，群号 659022753"
    width="300"
  />
</p>

<p align="center">
  <strong>QQ 群：659022753</strong>
</p>

---

## 许可与免责声明

- 本项目基于 [Apache License 2.0](https://github.com/OpenFuckJob/FuckJob/blob/master/LICENSE) 开源。
- 本工具仅供个人求职辅助用途，使用者应遵守各招聘平台服务条款并合理配置安全上限与节流策略。开发者不对因使用本工具导致的账号限制、数据丢失或其他后果承担责任。
