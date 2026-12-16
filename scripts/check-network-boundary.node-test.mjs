import assert from "node:assert/strict";
import test from "node:test";
import {
  checkFrontendRawNetworkCalls,
  checkNetworkBoundary,
  checkTauriCapabilities,
  checkTauriCsp,
} from "./check-network-boundary.mjs";

test("real repository passes network boundary, CSP, and least-privilege capability checks", async () => {
  const res = await checkNetworkBoundary(process.cwd());
  assert.equal(res.ok, true, `Unexpected violations:\n${res.violations.join("\n")}`);
});

test("checkTauriCsp accepts hardened CSP and rejects missing hardening directives or non-IPC origins", () => {
  const valid = JSON.stringify({
    app: {
      security: {
        csp: "default-src 'self'; img-src 'self' data: blob:; style-src 'self' 'unsafe-inline'; font-src 'self' data:; connect-src ipc: http://ipc.localhost https://ipc.localhost; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
      },
    },
  });
  assert.deepEqual(checkTauriCsp(valid, "src-tauri/tauri.conf.json"), []);

  const missingHardening = JSON.stringify({
    app: {
      security: {
        csp: "default-src 'self'; connect-src ipc: http://ipc.localhost https://ipc.localhost",
      },
    },
  });
  const missingViolations = checkTauriCsp(missingHardening, "src-tauri/tauri.conf.json");
  assert.equal(missingViolations.length, 4);
  for (const directive of ["object-src", "base-uri", "form-action", "frame-ancestors"]) {
    assert.ok(
      missingViolations.some((v) => v.includes(directive)),
      `Expected missing ${directive} violation`,
    );
  }

  const widened = JSON.stringify({
    app: {
      security: {
        csp: "default-src 'self' https:; connect-src ipc: https://api.example.com; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
      },
    },
  });
  const widenedViolations = checkTauriCsp(widened, "src-tauri/tauri.conf.json");
  assert.ok(widenedViolations.some((v) => v.includes("default-src")));
  assert.ok(widenedViolations.some((v) => v.includes("https://api.example.com")));
});

test("checkTauriCapabilities allows minimal permissions and rejects broad or disallowed plugins", () => {
  const valid = JSON.stringify({
    identifier: "default",
    windows: ["main"],
    permissions: [
      "core:app:allow-version",
      "core:event:allow-listen",
      "core:event:allow-unlisten",
      "core:resources:allow-close",
      "dialog:allow-open",
      "dialog:allow-save",
      "process:allow-restart",
      "updater:default",
    ],
  });
  assert.deepEqual(checkTauriCapabilities(valid, "src-tauri/capabilities/default.json"), []);

  const broad = JSON.stringify({
    identifier: "default",
    windows: ["main"],
    remote: { urls: ["https://evil.example.com/*"] },
    permissions: [
      "core:default",
      "dialog:default",
      "notification:default",
      "opener:default",
      "process:default",
      "opener:allow-open-url",
      "http:default",
      { identifier: "fs:allow-read-text-file", allow: [{ path: "**" }] },
    ],
  });
  const violations = checkTauriCapabilities(broad, "src-tauri/capabilities/default.json");
  assert.ok(violations.some((v) => v.includes("remote URL")));
  assert.ok(violations.some((v) => v.includes("core:default")));
  assert.ok(violations.some((v) => v.includes("dialog:default")));
  assert.ok(violations.some((v) => v.includes("notification:default")));
  assert.ok(violations.some((v) => v.includes("opener:default")));
  assert.ok(violations.some((v) => v.includes("process:default")));
  assert.ok(violations.some((v) => v.includes("opener:allow-open-url")));
  assert.ok(violations.some((v) => v.includes("http:default")));
  assert.ok(violations.some((v) => v.includes("fs:allow-read-text-file")));
});

test("checkFrontendRawNetworkCalls rejects raw fetch, XHR, sendBeacon, and axios", () => {
  const sample = `
    import axios from "axios";
    export function bad() {
      fetch("https://example.com");
      new XMLHttpRequest();
      navigator.sendBeacon("https://example.com", "x");
      return axios.get("https://example.com");
    }
  `;
  const violations = checkFrontendRawNetworkCalls(sample, "src/bad.ts");
  assert.ok(violations.some((v) => v.includes("axios")));
  assert.ok(violations.some((v) => v.includes("fetch")));
  assert.ok(violations.some((v) => v.includes("XMLHttpRequest")));
  assert.ok(violations.some((v) => v.includes("sendBeacon")));
});
