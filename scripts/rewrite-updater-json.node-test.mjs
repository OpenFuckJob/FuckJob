import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import { rewriteUpdaterUrls } from "./rewrite-updater-json.mjs";

const REWRITE_SCRIPT = resolve(import.meta.dirname, "rewrite-updater-json.mjs");

const release = {
  tag_name: "v0.1.6",
  body: "本版本新增模拟面试异步报告。",
  repository: { full_name: "OpenFuckJob/FuckJob" },
  assets: [
    {
      id: 123,
      name: "OfferFlow_0.1.6_x64-setup.exe",
      url: "https://api.github.com/repos/OpenFuckJob/FuckJob/releases/assets/123",
      browser_download_url:
        "https://github.com/OpenFuckJob/FuckJob/releases/download/v0.1.6/OfferFlow_0.1.6_x64-setup.exe",
    },
  ],
};

test("rewrites GitHub API asset URLs to public browser downloads", () => {
  const updater = {
    version: "0.1.6",
    platforms: {
      "windows-x86_64": {
        signature: "signature",
        url: "https://api.github.com/repos/OpenFuckJob/FuckJob/releases/assets/123",
      },
      "windows-x86_64-nsis": {
        signature: "signature",
        url: "https://api.github.com/repos/OpenFuckJob/FuckJob/releases/assets/123",
      },
    },
  };

  const result = rewriteUpdaterUrls(updater, release);

  assert.equal(
    result.platforms["windows-x86_64"].url,
    release.assets[0].browser_download_url,
  );
  assert.equal(
    result.platforms["windows-x86_64-nsis"].url,
    release.assets[0].browser_download_url,
  );
  assert.match(updater.platforms["windows-x86_64"].url, /api\.github\.com/);
  assert.equal(result.notes, release.body);
});

test("aliases darwin platform keys for compatibility with both tauri updater formats", () => {
  const macRelease = {
    ...release,
    assets: [
      {
        id: 456,
        name: "OfferFlow_0.1.6_aarch64.app.tar.gz",
        url: "https://api.github.com/repos/OpenFuckJob/FuckJob/releases/assets/456",
        browser_download_url:
          "https://github.com/OpenFuckJob/FuckJob/releases/download/v0.1.6/OfferFlow_0.1.6_aarch64.app.tar.gz",
      },
    ],
  };
  const updater = {
    version: "0.1.6",
    platforms: {
      "darwin-aarch64": {
        signature: "sig",
        url: "https://api.github.com/repos/OpenFuckJob/FuckJob/releases/assets/456",
      },
    },
  };
  const result = rewriteUpdaterUrls(updater, macRelease);
  assert.equal(
    result.platforms["darwin-aarch64"].url,
    macRelease.assets[0].browser_download_url,
  );
  assert.equal(
    result.platforms["darwin-aarch64-app"].url,
    macRelease.assets[0].browser_download_url,
  );
});

test("keeps updater notes when the release has no description", () => {
  const publicUrl = release.assets[0].browser_download_url;
  const result = rewriteUpdaterUrls(
    { notes: "原始说明", platforms: { "windows-x86_64": { url: publicUrl } } },
    { ...release, body: "  " },
  );

  assert.equal(result.notes, "原始说明");
});

test("rejects API URLs that reference a missing release asset", () => {
  assert.throws(
    () =>
      rewriteUpdaterUrls(
        {
          platforms: {
            "windows-x86_64": {
              url: "https://api.github.com/repos/OpenFuckJob/FuckJob/releases/assets/999",
            },
          },
        },
        release,
      ),
    /不存在的 Release 资产 999/,
  );
});

test("accepts an already-public URL for the same release", () => {
  const publicUrl = release.assets[0].browser_download_url;
  const result = rewriteUpdaterUrls(
    { platforms: { "windows-x86_64": { url: publicUrl } } },
    release,
  );

  assert.equal(result.platforms["windows-x86_64"].url, publicUrl);
});

test("rewrites draft untagged asset URLs to the final tagged release URL", () => {
  const draftRelease = {
    ...release,
    assets: [
      {
        ...release.assets[0],
        browser_download_url:
          "https://github.com/OpenFuckJob/FuckJob/releases/download/untagged-f484c740cbb349d3be94/OfferFlow_0.1.6_x64-setup.exe",
      },
    ],
  };
  const result = rewriteUpdaterUrls(
    {
      platforms: {
        "windows-x86_64": {
          url: draftRelease.assets[0].browser_download_url,
        },
      },
    },
    draftRelease,
  );

  assert.equal(
    result.platforms["windows-x86_64"].url,
    "https://github.com/OpenFuckJob/FuckJob/releases/download/v0.1.6/OfferFlow_0.1.6_x64-setup.exe",
  );
});

test("T2-CF04-03: rejects updater manifest missing .signature or non-semver tag (API + CLI)", () => {
  const publicUrl = release.assets[0].browser_download_url;

  // 1. Direct API: explicit empty signature is always rejected
  assert.throws(
    () =>
      rewriteUpdaterUrls(
        {
          platforms: {
            "windows-x86_64": { signature: "   ", url: publicUrl },
          },
        },
        release,
      ),
    /签名/,
  );

  // 2. Direct API with requireSignature: missing signature is rejected
  assert.throws(
    () =>
      rewriteUpdaterUrls(
        {
          platforms: {
            "windows-x86_64": { url: publicUrl },
          },
        },
        release,
        { requireSignature: true },
      ),
    /缺少有效签名/,
  );

  // 3. Direct API with non-semver tag
  assert.throws(
    () =>
      rewriteUpdaterUrls(
        {
          platforms: {
            "windows-x86_64": { signature: "sig", url: publicUrl },
          },
        },
        { ...release, tag_name: "release-latest" },
        { requireSemverTag: true },
      ),
    /v<semver>/,
  );

  // 4. CLI invocation exits non-zero when .signature is missing or tag is non-semver
  const dir = mkdtempSync(join(tmpdir(), "fj-updater-"));
  try {
    const latestMissingSig = join(dir, "latest-missing-sig.json");
    const releaseValid = join(dir, "release-valid.json");
    writeFileSync(
      latestMissingSig,
      JSON.stringify({
        version: "0.1.6",
        platforms: {
          "windows-x86_64": {
            url: "https://api.github.com/repos/OpenFuckJob/FuckJob/releases/assets/123",
          },
        },
      }),
      "utf8",
    );
    writeFileSync(releaseValid, JSON.stringify(release), "utf8");

    const missingSigRun = spawnSync(
      process.execPath,
      [REWRITE_SCRIPT, latestMissingSig, releaseValid],
      { encoding: "utf8" },
    );
    assert.notEqual(missingSigRun.status, 0);
    assert.match(missingSigRun.stderr, /缺少有效签名/);

    const latestValid = join(dir, "latest-valid.json");
    const releaseBadTag = join(dir, "release-bad-tag.json");
    writeFileSync(
      latestValid,
      JSON.stringify({
        version: "0.1.6",
        platforms: {
          "windows-x86_64": {
            signature: "valid-sig",
            url: "https://api.github.com/repos/OpenFuckJob/FuckJob/releases/assets/123",
          },
        },
      }),
      "utf8",
    );
    writeFileSync(
      releaseBadTag,
      JSON.stringify({
        ...release,
        tag_name: "nightly",
        assets: [
          {
            ...release.assets[0],
            browser_download_url:
              "https://github.com/OpenFuckJob/FuckJob/releases/download/nightly/OfferFlow_0.1.6_x64-setup.exe",
          },
        ],
      }),
      "utf8",
    );

    const badTagRun = spawnSync(
      process.execPath,
      [REWRITE_SCRIPT, latestValid, releaseBadTag],
      { encoding: "utf8" },
    );
    assert.notEqual(badTagRun.status, 0);
    assert.match(badTagRun.stderr, /v<semver>/);

    const badFlagRun = spawnSync(
      process.execPath,
      [REWRITE_SCRIPT, latestValid, releaseValid, "--tag", "0.1.6"],
      { encoding: "utf8" },
    );
    assert.notEqual(badFlagRun.status, 0);
    assert.match(badFlagRun.stderr, /v<semver>/);

    // Valid CLI run succeeds and rewrites latest.json
    const okRun = spawnSync(
      process.execPath,
      [REWRITE_SCRIPT, latestValid, releaseValid, "--tag", "v0.1.6"],
      { encoding: "utf8" },
    );
    assert.equal(okRun.status, 0, okRun.stderr);
    const rewritten = JSON.parse(readFileSync(latestValid, "utf8"));
    assert.equal(
      rewritten.platforms["windows-x86_64"].url,
      release.assets[0].browser_download_url,
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
