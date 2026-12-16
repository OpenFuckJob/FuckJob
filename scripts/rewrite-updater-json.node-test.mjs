import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import test from "node:test";
import {
  buildPlatformUpdaterManifest,
  mergeUpdaterManifests,
  resolveReleasedAssetName,
  rewriteUpdaterUrls,
} from "./rewrite-updater-json.mjs";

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

const multiPlatformRelease = {
  tag_name: "v0.4.1",
  body: "三平台联合发布说明。",
  assets: [
    {
      id: 1001,
      name: "OfferFlow_0.4.1_aarch64.app.tar.gz",
      url: "https://api.github.com/repos/OpenFuckJob/FuckJob/releases/assets/1001",
      browser_download_url:
        "https://github.com/OpenFuckJob/FuckJob/releases/download/untagged-abc123/OfferFlow_0.4.1_aarch64.app.tar.gz",
    },
    {
      id: 1002,
      name: "OfferFlow_0.4.1_x64.app.tar.gz",
      url: "https://api.github.com/repos/OpenFuckJob/FuckJob/releases/assets/1002",
      browser_download_url:
        "https://github.com/OpenFuckJob/FuckJob/releases/download/untagged-abc123/OfferFlow_0.4.1_x64.app.tar.gz",
    },
    {
      id: 1003,
      name: "OfferFlow_0.4.1_x64-setup.exe",
      url: "https://api.github.com/repos/OpenFuckJob/FuckJob/releases/assets/1003",
      browser_download_url:
        "https://github.com/OpenFuckJob/FuckJob/releases/download/untagged-abc123/OfferFlow_0.4.1_x64-setup.exe",
    },
  ],
};

test("requirePlatforms enforces all required platforms after alias expansion", () => {
  const incomplete = {
    version: "0.4.1",
    platforms: {
      "darwin-aarch64-app": {
        signature: "sig-arm",
        url: "https://api.github.com/repos/OpenFuckJob/FuckJob/releases/assets/1001",
      },
      "windows-x86_64": {
        signature: "sig-win",
        url: "https://api.github.com/repos/OpenFuckJob/FuckJob/releases/assets/1003",
      },
    },
  };

  assert.throws(
    () =>
      rewriteUpdaterUrls(incomplete, multiPlatformRelease, {
        requireSignature: true,
        requireSemverTag: true,
        tag: "v0.4.1",
        requirePlatforms: ["darwin-aarch64", "darwin-x86_64", "windows-x86_64"],
      }),
    /缺少必需平台条目：darwin-x86_64/,
  );

  const completeViaAlias = {
    version: "0.4.1",
    platforms: {
      "darwin-aarch64-app": {
        signature: "sig-arm",
        url: "https://api.github.com/repos/OpenFuckJob/FuckJob/releases/assets/1001",
      },
      "darwin-x86_64": {
        signature: "sig-x64",
        url: "https://api.github.com/repos/OpenFuckJob/FuckJob/releases/assets/1002",
      },
      "windows-x86_64": {
        signature: "sig-win",
        url: "https://api.github.com/repos/OpenFuckJob/FuckJob/releases/assets/1003",
      },
    },
  };

  const result = rewriteUpdaterUrls(completeViaAlias, multiPlatformRelease, {
    requireSignature: true,
    requireSemverTag: true,
    tag: "v0.4.1",
    requirePlatforms: ["darwin-aarch64", "darwin-x86_64", "windows-x86_64"],
  });

  assert.equal(
    result.platforms["darwin-aarch64"].url,
    "https://github.com/OpenFuckJob/FuckJob/releases/download/v0.4.1/OfferFlow_0.4.1_aarch64.app.tar.gz",
  );
  assert.equal(
    result.platforms["darwin-x86_64-app"].url,
    "https://github.com/OpenFuckJob/FuckJob/releases/download/v0.4.1/OfferFlow_0.4.1_x64.app.tar.gz",
  );
});

test("mergeUpdaterManifests combines fragments, picks latest pub_date, and rejects conflicts", () => {
  const merged = mergeUpdaterManifests([
    {
      version: "0.4.1",
      pub_date: "2026-12-08T02:56:08.000Z",
      platforms: {
        "darwin-x86_64": { signature: "sig-x64", url: "https://example.invalid/x64" },
      },
    },
    {
      version: "0.4.1",
      pub_date: "2026-12-08T02:59:18.000Z",
      platforms: {
        "windows-x86_64": { signature: "sig-win", url: "https://example.invalid/win" },
        "darwin-x86_64": { signature: "sig-x64", url: "https://example.invalid/x64" },
      },
    },
  ]);

  assert.equal(merged.version, "0.4.1");
  assert.equal(merged.pub_date, "2026-12-08T02:59:18.000Z");
  assert.deepEqual(Object.keys(merged.platforms).sort(), ["darwin-x86_64", "windows-x86_64"]);

  // Version mismatch rejected
  assert.throws(
    () =>
      mergeUpdaterManifests([
        { version: "0.4.1", platforms: { "darwin-aarch64": { signature: "s", url: "u" } } },
        { version: "0.4.2", platforms: { "windows-x86_64": { signature: "s", url: "u" } } },
      ]),
    /版本不一致/,
  );

  // Conflicting duplicate platform definition rejected
  assert.throws(
    () =>
      mergeUpdaterManifests([
        { version: "0.4.1", platforms: { "darwin-aarch64": { signature: "s1", url: "u1" } } },
        { version: "0.4.1", platforms: { "darwin-aarch64": { signature: "s2", url: "u1" } } },
      ]),
    /冲突定义/,
  );
});

test("resolveReleasedAssetName and buildPlatformUpdaterManifest match tauri-action asset naming", () => {
  assert.equal(
    resolveReleasedAssetName({
      sigPath:
        "/Users/runner/work/FuckJob/src-tauri/target/aarch64-apple-darwin/release/bundle/macos/OfferFlow.app.tar.gz.sig",
      sigExt: ".app.tar.gz.sig",
      productName: "OfferFlow",
      version: "0.4.1",
      assetArch: "aarch64",
    }),
    "OfferFlow_0.4.1_aarch64.app.tar.gz",
  );
  assert.equal(
    resolveReleasedAssetName({
      sigPath:
        "D:\\a\\FuckJob\\FuckJob\\src-tauri\\target\\x86_64-pc-windows-msvc\\release\\bundle\\nsis\\OfferFlow_0.4.1_x64-setup.exe.sig",
      sigExt: "-setup.exe.sig",
      productName: "OfferFlow",
      version: "0.4.1",
      assetArch: "x64",
    }),
    "OfferFlow_0.4.1_x64-setup.exe",
  );

  const frag = buildPlatformUpdaterManifest({
    version: "0.4.1",
    tag: "v0.4.1",
    repo: "OpenFuckJob/FuckJob",
    platform: "windows-x86_64",
    bundle: "nsis",
    signature: "  sig-win\n",
    assetName: "OfferFlow_0.4.1_x64-setup.exe",
    pubDate: "2026-12-08T03:00:00.000Z",
  });
  assert.equal(frag.platforms["windows-x86_64"].signature, "sig-win");
  assert.equal(
    frag.platforms["windows-x86_64-nsis"].url,
    "https://github.com/OpenFuckJob/FuckJob/releases/download/v0.4.1/OfferFlow_0.4.1_x64-setup.exe",
  );
});

test("CLI --emit-fragment + --merge + --require-platforms builds verified multi-platform latest.json", () => {
  const dir = mkdtempSync(join(tmpdir(), "fj-updater-merge-"));
  try {
    const tauriConfPath = join(dir, "tauri.conf.json");
    writeFileSync(
      tauriConfPath,
      JSON.stringify({ productName: "OfferFlow", version: "0.4.1" }),
      "utf8",
    );

    const armSig = join(dir, "OfferFlow.app.tar.gz.sig");
    const x64Sig = join(dir, "x64", "OfferFlow.app.tar.gz.sig");
    const winSig = join(dir, "OfferFlow_0.4.1_x64-setup.exe.sig");
    writeFileSync(armSig, "sig-darwin-arm64\n", "utf8");
    const x64DirRun = spawnSync(
      process.execPath,
      [
        "-e",
        `const fs=require('node:fs');fs.mkdirSync(${JSON.stringify(join(dir, "x64"))},{recursive:true});fs.writeFileSync(${JSON.stringify(x64Sig)},'sig-darwin-x64\\n')`,
      ],
      { encoding: "utf8" },
    );
    assert.equal(x64DirRun.status, 0, x64DirRun.stderr);
    writeFileSync(winSig, "sig-windows-x64\n", "utf8");

    const fragArm = join(dir, "manifests", "updater-aarch64-apple-darwin.json");
    const fragX64 = join(dir, "manifests", "updater-x86_64-apple-darwin.json");
    const fragWin = join(dir, "manifests", "updater-x86_64-pc-windows-msvc.json");

    const emitCases = [
      {
        out: fragArm,
        env: {
          ARTIFACT_PATHS: JSON.stringify([join(dir, "OfferFlow_0.4.1_aarch64.dmg"), armSig]),
          APP_VERSION: "0.4.1",
          GH_REPO: "OpenFuckJob/FuckJob",
          RELEASE_TAG: "v0.4.1",
          UPDATER_PLATFORM: "darwin-aarch64",
          UPDATER_BUNDLE: "app",
          SIG_EXT: ".app.tar.gz.sig",
          ASSET_ARCH: "aarch64",
        },
      },
      {
        out: fragX64,
        env: {
          ARTIFACT_PATHS: JSON.stringify([x64Sig]),
          APP_VERSION: "0.4.1",
          GH_REPO: "OpenFuckJob/FuckJob",
          RELEASE_TAG: "v0.4.1",
          UPDATER_PLATFORM: "darwin-x86_64",
          UPDATER_BUNDLE: "app",
          SIG_EXT: ".app.tar.gz.sig",
          ASSET_ARCH: "x64",
        },
      },
      {
        out: fragWin,
        env: {
          ARTIFACT_PATHS: JSON.stringify([winSig]),
          APP_VERSION: "0.4.1",
          GH_REPO: "OpenFuckJob/FuckJob",
          RELEASE_TAG: "v0.4.1",
          UPDATER_PLATFORM: "windows-x86_64",
          UPDATER_BUNDLE: "nsis",
          SIG_EXT: "-setup.exe.sig",
          ASSET_ARCH: "x64",
        },
      },
    ];

    for (const item of emitCases) {
      const res = spawnSync(
        process.execPath,
        [REWRITE_SCRIPT, "--emit-fragment", item.out, "--tauri-config", tauriConfPath],
        { encoding: "utf8", env: { ...process.env, ...item.env } },
      );
      assert.equal(res.status, 0, res.stderr);
    }

    const releasePath = join(dir, "release.json");
    writeFileSync(releasePath, JSON.stringify(multiPlatformRelease), "utf8");
    const outLatest = join(dir, "out", "latest.json");

    // Merging only 2 of 3 fragments fails --require-platforms
    const missingWinRun = spawnSync(
      process.execPath,
      [
        REWRITE_SCRIPT,
        outLatest,
        releasePath,
        "--merge",
        `${fragArm},${fragX64}`,
        "--tag",
        "v0.4.1",
        "--require-platforms",
        "darwin-aarch64,darwin-x86_64,windows-x86_64",
      ],
      { encoding: "utf8" },
    );
    assert.notEqual(missingWinRun.status, 0);
    assert.match(missingWinRun.stderr, /缺少必需平台条目：windows-x86_64/);

    // Unknown flag fails fast
    const badFlag = spawnSync(
      process.execPath,
      [REWRITE_SCRIPT, outLatest, releasePath, "--unknown-flag"],
      { encoding: "utf8" },
    );
    assert.notEqual(badFlag.status, 0);
    assert.match(badFlag.stderr, /未知参数/);

    // Full 3-platform merge succeeds
    const mergeRun = spawnSync(
      process.execPath,
      [
        REWRITE_SCRIPT,
        outLatest,
        releasePath,
        "--merge",
        `${fragArm},${fragX64},${fragWin}`,
        "--tag",
        "v0.4.1",
        "--require-platforms",
        "darwin-aarch64,darwin-x86_64,windows-x86_64",
      ],
      { encoding: "utf8" },
    );
    assert.equal(mergeRun.status, 0, mergeRun.stderr);

    const latest = JSON.parse(readFileSync(outLatest, "utf8"));
    assert.equal(latest.version, "0.4.1");
    assert.equal(latest.notes, multiPlatformRelease.body);
    assert.ok(latest.pub_date);
    assert.deepEqual(Object.keys(latest.platforms).sort(), [
      "darwin-aarch64",
      "darwin-aarch64-app",
      "darwin-x86_64",
      "darwin-x86_64-app",
      "windows-x86_64",
      "windows-x86_64-nsis",
    ]);
    assert.equal(
      latest.platforms["darwin-aarch64"].url,
      "https://github.com/OpenFuckJob/FuckJob/releases/download/v0.4.1/OfferFlow_0.4.1_aarch64.app.tar.gz",
    );
    assert.equal(
      latest.platforms["darwin-x86_64"].url,
      "https://github.com/OpenFuckJob/FuckJob/releases/download/v0.4.1/OfferFlow_0.4.1_x64.app.tar.gz",
    );
    assert.equal(
      latest.platforms["windows-x86_64"].url,
      "https://github.com/OpenFuckJob/FuckJob/releases/download/v0.4.1/OfferFlow_0.4.1_x64-setup.exe",
    );
    assert.equal(latest.platforms["windows-x86_64-nsis"].signature, "sig-windows-x64");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
