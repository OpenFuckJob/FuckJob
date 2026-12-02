import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { JSDOM } from "jsdom";

const source = readFileSync(new URL("../src-tauri/src/rpa/boss/handler/send_message.rs", import.meta.url), "utf8");
const syncSource = readFileSync(new URL("../src-tauri/src/rpa/boss/handler/sync_chat_history.rs", import.meta.url), "utf8");

function capture(html) {
  const match = source.match(/const BOSS_SEND_STATE_SCRIPT: &str = r#"([\s\S]*?)"#;/);
  assert.ok(match, "BOSS sending must capture the draft, button readiness and outgoing messages");
  const window = new JSDOM(html, { runScripts: "outside-only" }).window;
  return window.eval(match[1]);
}

function captureBossSyncDom(html) {
  const cardsMatch = syncSource.match(
    /fn collect_boss_dom_cards[\s\S]*?\.run_js_await\(\s*r#"([\s\S]*?)"#,/,
  );
  const labelMatch = syncSource.match(
    /fn read_unread_label_count[\s\S]*?\.run_js_await\(\s*r#"([\s\S]*?)"#,/,
  );
  assert.ok(cardsMatch, "BOSS zero-click sync must extract collect_boss_dom_cards script");
  assert.ok(labelMatch, "BOSS zero-click sync must extract read_unread_label_count script");

  const window = new JSDOM(html, { runScripts: "outside-only" }).window;
  Object.defineProperty(window.HTMLElement.prototype, "innerText", {
    configurable: true,
    get() {
      return this.textContent ?? "";
    },
  });
  const isLayoutVisible = (el) => {
    let cur = el;
    while (cur && cur.nodeType === 1) {
      const style = window.getComputedStyle(cur);
      if (style.display === "none" || style.visibility === "hidden" || cur.hidden) return false;
      cur = cur.parentElement;
    }
    return true;
  };
  Object.defineProperty(window.HTMLElement.prototype, "offsetWidth", {
    configurable: true,
    get() {
      return isLayoutVisible(this) ? 24 : 0;
    },
  });
  Object.defineProperty(window.HTMLElement.prototype, "offsetHeight", {
    configurable: true,
    get() {
      return isLayoutVisible(this) ? 18 : 0;
    },
  });

  return {
    cards: Array.from(window.eval(cardsMatch[1])),
    unreadLabelCount: window.eval(labelMatch[1]),
  };
}

test("capture only outgoing text messages, excluding incoming messages and cards", () => {
  const state = capture(`
    <div id="chat-input" contenteditable="true">你好</div>
    <div class="chat-op"><button class="btn-send">发送</button></div>
    <div class="message-item item-myself"><div class="text-content">旧招呼</div></div>
    <div class="message-item item-friend"><div class="text-content">你好</div></div>
    <div class="message-item item-myself"><div class="message-card-wrap">你好</div></div>
  `);
  assert.deepEqual(Array.from(state.messages), ["旧招呼"]);
  assert.equal(state.inputText, "你好");
  assert.equal(state.sendEnabled, true);
});

test("a CSS-disabled send button must not be treated as ready", () => {
  const state = capture('<div id="chat-input"></div><div class="chat-op"><button class="btn-send disabled">发送</button></div>');
  assert.equal(state.sendEnabled, false);
});

test("an unavailable composer must not be treated as a cleared draft", () => {
  const state = capture('<div class="message-item item-myself"><div class="text-content">你好</div></div>');
  assert.equal(state.inputExists, false);
  assert.equal(state.sendEnabled, false);
});

test("failed outgoing bubbles do not count as send evidence", () => {
  const state = capture(`
    <div id="chat-input"></div>
    <div class="message-item item-myself"><div class="text-content">你好</div><div class="message-status status-error"></div></div>
    <div class="message-item item-myself"><div class="text-content">已发送</div></div>
  `);
  assert.deepEqual(Array.from(state.messages), ["已发送"]);
});

test("T2-CF12-03: captures visible .notice-badge unread count when API unreadMsgCount is 0 and ignores hidden badges", () => {
  const apiEntry = {
    encryptJobId: "boss-job-live-1",
    brandName: "深蓝智能",
    name: "陈女士",
    unreadMsgCount: 0,
    lastMessageInfo: { showText: "方便发一份简历吗？" },
  };
  assert.equal(apiEntry.unreadMsgCount, 0);

  const { cards, unreadLabelCount } = captureBossSyncDom(`
    <ul class="label-list">
      <li><span class="label-name">全部</span></li>
      <li><span class="label-name">未读(3)</span></li>
    </ul>
    <div class="user-list-content">
      <div class="friend-content">
        <div class="title-box">
          <div class="name-box">
            <span class="name-text">陈女士</span>
            <span>深蓝智能</span>
            <span>招聘经理</span>
          </div>
        </div>
        <div class="last-msg-text">方便发一份简历吗？</div>
        <span class="notice-badge">3</span>
      </div>
      <div class="friend-content">
        <div class="title-box">
          <div class="name-box">
            <span class="name-text">王先生</span>
            <span>星云数据</span>
            <span>HR</span>
          </div>
        </div>
        <div class="last-msg-text">已投递</div>
        <span class="notice-badge" style="display: none">9</span>
      </div>
    </div>
  `);

  assert.equal(unreadLabelCount, 3);
  assert.equal(cards.length, 2);
  assert.equal(cards[0].boss_name, "陈女士");
  assert.equal(cards[0].company, "深蓝智能");
  assert.equal(cards[0].unread_count, 3);
  assert.equal(cards[1].boss_name, "王先生");
  assert.equal(cards[1].unread_count, 0);
});
