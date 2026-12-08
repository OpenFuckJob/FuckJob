# 51job 同步策略与跨平台 API-first 核实记录（#81）

> 核实日期：2026-12-08  
> 关联议题：#81（猎聘 / 51job 同步迁移 API-first，复制 BOSS 混合式，降低选择器脆弱度）

---

## 一、51job `myjob` 投递状态同步：保留 DOM 解析结论

**结论**：`src-tauri/src/rpa/job51/mod.rs::sync_delivery_status_on_page` 与 `src-tauri/src/rpa/job51/ui.js::collectMyJobs51` **维持现有 DOM 解析路径，暂不替换为未核实的私有 JSON 接口**，并保持与 BOSS / 猎聘一致的 `sync_state_dao` 统一信号管线。

### 保留理由

1. **阿里云盾滑块与强风控门控无法借 API 绕开**：51job 在 `we.51job.com` 与 `jobs.51job.com` 上高频触发阿里云盾滑动验证（`mod.rs` 内已有 `resolve_slider` / `SliderRecovery` / `native_slider.ps1` 专职处理超时刷新、原生鼠标滑动与人工接管）。即便在真实页面内挂载 XHR / `listen_url` 拦截，仍须完整打开 `https://we.51job.com/pc/my/myjob` 并通过滑块验证，无法减少页面加载或降低风控暴露面。
2. **缺少真机登录态抓包契约，不硬凑未验证端点**：`myjob` 后端列表接口受登录态 Cookie、Referer 与签名参数约束，当前仓库无真机抓包样本；盲猜接口路径、分页参数与状态数字枚举码（`已查看` / `有意向` / `面试邀请` / `不合适`）比直接匹配页面中文状态文案更脆弱，违背 #81「端点拿不到或风控过强时保留 DOM、不硬凑」的原则。
3. **无 IM 会话与未读红点副作用**：51job 在 OfferFlow 中为纯直投平台（无站内聊天与未读红点）。`sync_delivery_status_on_page` 仅只读分页扫描「我的申请」（上限 `MAX_MYJOB_PAGES = 5`），不触发任何写操作，也不存在 BOSS / 猎聘「点击会话消红点」的核心痛点。
4. **现有 DOM 解析已具备多重容错并已汇入统一信号管线**：
   - `ui.js` 的 `collectMyJobs51` 组合了多组卡片选择器与 `a[href]` 反向定位卡片、`sensorsdata` JSON / URL 正则双路提取 `jobId`，以及状态标签 + 卡片全文正则双路兜底；分页采用卡片签名（`myJobSignature51`）确认翻页生效。
   - `mod.rs` 的 `build_job51_sync_signal` 已统一输出 `sync_state_dao::SyncedJobSignal` 与 `PlatformSyncMeta`：严格将「已查看」归为被动浏览（`hr_read: true`、`last_message_received: Some(false)`，不虚增回复率），与「有意向 / 收到约面 / 不合适」明确分流，同状态重复同步幂等保留既有时间戳，并自动销项 `resume_delivery_pending` 与 `manual_review_dao`。
   - Rust 单测（`mod.rs` `myjob_*`）与 Node DOM 测试（`scripts/job51-dom.node-test.mjs`）已锁定解析与回归行为。

### 后续演进前提

若后续完成 `we.51job.com/pc/my/myjob` 真机登录态抓包并确认稳定的 JSON 端点、状态枚举映射与真实状态变更时间戳，可在 `sync_delivery_status_on_page` 导航与翻页前前置挂载请求记录器（或 `page.listen_url`），解析成功走接口、失败自动回退 `collectMyJobs51`，下游 `build_job51_sync_signal` 与 `sync_state_dao` 无需改动。

---

## 二、猎聘（Liepin）API-first 现状核实

### 关键发现

#81 背景中以 `listen_url` 全库搜索误判猎聘为纯 DOM 驱动。逐文件核实 `src-tauri/src/rpa/liepin/` 后确认：**猎聘 IM 同步、未读回复与登录校验均已完成 API-first + DOM 回退架构**。

因 CDP `listen_url` 在猎聘 C 端页面实测收不到包（见 `reply_unread.rs` 注释），猎聘采用的是**页面内注入 `fetch`/`XMLHttpRequest` POST 记录器**（`position_say_hello::install_request_recorder` 写入 `window.__fjRequestRecords`，对 `com.liepin.im.*` 保留 400KB 完整响应体），与 BOSS 混合式同属「真实页面驱动 + 被动捕获 JSON 响应」路线。

### 逐模块核实清单

| 模块 | 当前机制 | 已走 JSON 接口 | 仍依赖 DOM 的部分 | 备注 |
| :--- | :--- | :--- | :--- | :--- |
| `handler/login_check.rs` | **API-first + DOM 回退** | `POST https://api-c.liepin.com/api/com.liepin.usercx.pc.user.base-property`（`c.liepin.com` 页内 `fetch`，携带 `credentials: "include"`、`XSRF-TOKEN`、`X-Fscp-*` 头，最多 3 次重试） | 接口返回 `Unknown`（CORS/网络/改版）时回退 `PROBE_LOGIN_STATE_SCRIPT` 检测 URL 与页面元素 | `flag == 1 && data.userName` 判已登录；401/403 或明确未登录文案判失效 |
| `handler/sync_chat_history.rs` | **API-first（零点击）+ DOM 回退** | `install_request_recorder` 捕获 `com.liepin.im.c.contact.get-contact-list`（解析 `oppositeImId`、`jobId`/`ejobId`/`encodeJobId`/`positionId`、`unReadCnt`、`company`、`jobTitle`、`salary`、`dqName`/`city`、`lastMsg*`、`lastMsgTime`、`direction`） | 点击 `.im-ui-basic-entry` 打开抽屉、滚动会话容器；接口未捕获或解析失败时回退 `collect_liepin_contacts_from_dom`（`.im-ui-contact-list-item` / `data-tlg-ext` / `.ant-im-badge-count`） | 全程不点开会话卡、**零消红点**；仅 API 条目允许补录历史岗位；`hr_read` 暂置 `false`（待真机核实接口是否含对方已读回执字段） |
| `handler/reply_unread.rs` | **API-first + DOM 回退** | 1. 会话列表：`com.liepin.im.c.contact.get-contact-list`（`unReadCnt > 0`）<br>2. 聊天记录：`com.liepin.im.c.chat.chat-list`（解析雪花 `msgId`、`direction`、`msgTime`、`revokeFlag`、二次转义 `payload` 与 `extType` 200/201/206/214） | 打开抽屉、滚动列表、按 `[data-tlg-ext*='<imid>']` 点击会话卡；接口失败回退 `collect_unread_contacts_from_dom` / `collect_chat_messages_from_dom`（DOM 聊天记录无稳定 `mid`，仅作本轮上下文、不落库） | 明确避开语义相反的 `.im-ui-message-read-status`（`[未读]` 表示我方消息对方未看） |
| `handler/position_say_hello.rs` + `send_text.js` | **发送确认 API+DOM 联合；列表/详情纯 DOM** | `window.__fjRequestRecords` 确认文本发送 `com.liepin.im.c.chat.send-push`（及响应体每日上限检测），图片发送两阶段确认 `file.liepin.com` `/upload/` + `send-push` | 搜索条件点击（`apply_liepin_filters_for`）、列表卡片解析（`collect_jobs`）、详情页 JD 与联系入口点击（`text_from_first` / `LIEPIN_CONTACT_ENTRY_SELECTORS`）、投递状态确认、登录/验证码弹窗检测 | 如后续需降低猎聘搜索页选择器脆弱度，可参考 BOSS 在搜索页增加接口拦截 |
| `handler/actions.rs` | **纯 DOM** | 无 | 简历请求卡片检测（`.im-ui-common-message-card` + `button[btntext='同意']`）、附件发送入口标记；文本发送复用 `send_resources` | 属界面交互动作，无需 API 化 |
| `handler/login.rs` | **纯 DOM** | 无 | 二维码登录入口切换与二维码图片/canvas 导出 | 属扫码登录交互，无需 API 化 |

---

## 三、三平台统一「信号 → 阶段」管线对照

三平台同步均已统一汇入 `sync_state_dao::SyncedJobSignal` + `PlatformSyncMeta`，由 `command/job.rs::resolve_effective_stage` 统一推导阶段并供沉默待跟进排序与跟进起草消费：

| 平台 | 同步入口 | 主数据源 | 零点击 / 红点保护 | `hr_read` 信号 |
| :--- | :--- | :--- | :--- | :--- |
| BOSS | `rpa/boss/handler/sync_chat_history.rs` | CDP `listen_url("zprelation/friend/")`（`geekFilterByLabel` + `getGeekFriendList.json`）+ `.notice-badge` 融合，DOM 兜底 | 零点击不消红点 | 已接入（`lastMessageInfo.status == 2` 且 geek 发出） |
| 猎聘 | `rpa/liepin/handler/sync_chat_history.rs` | 页面 `fetch`/`XHR` 记录器捕获 `com.liepin.im.c.contact.get-contact-list`，DOM 兜底 | 零点击不消红点 | 暂置 `false`（待真机确认接口已读回执字段） |
| 51job | `rpa/job51/mod.rs::sync_delivery_status_on_page` | `we.51job.com/pc/my/myjob` 只读 DOM 解析（保留结论见第一节） | 无 IM 红点模型，全程只读 | 已接入（`Job51DeliveryStatus::Viewed` 映射 `hr_read: true` 且不计为回复） |
