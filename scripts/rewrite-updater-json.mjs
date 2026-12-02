import { readFile, writeFile } from "node:fs/promises";
import { pathToFileURL } from "node:url";

const API_ASSET_URL =
  /^https:\/\/api\.github\.com\/repos\/[^/]+\/[^/]+\/releases\/assets\/(?<id>\d+)$/;
export const SEMVER_TAG_RE = /^v\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/;

function publicAssetUrl(asset, releaseTag) {
  const draftUrl = new URL(asset.browser_download_url);
  const downloadMarker = "/releases/download/";
  const markerIndex = draftUrl.pathname.indexOf(downloadMarker);
  if (markerIndex < 0 || !asset.name) {
    throw new Error(`Release 资产地址无效：${asset.browser_download_url}`);
  }
  const repositoryPath = draftUrl.pathname.slice(0, markerIndex);
  return `${draftUrl.origin}${repositoryPath}${downloadMarker}${encodeURIComponent(releaseTag)}/${encodeURIComponent(asset.name)}`;
}

export function rewriteUpdaterUrls(updater, release, options = {}) {
  const { requireSignature = false, requireSemverTag = false, tag = null } = options;

  if (!updater?.platforms || typeof updater.platforms !== "object") {
    throw new Error("latest.json 缺少 platforms");
  }
  if (!release?.tag_name || !Array.isArray(release.assets)) {
    throw new Error("Release 元数据不完整");
  }
  if (tag !== null && tag !== undefined) {
    if (typeof tag !== "string" || !SEMVER_TAG_RE.test(tag)) {
      throw new Error(`发布标签必须使用 v<semver> 格式，当前值：${String(tag)}`);
    }
    if (tag !== release.tag_name) {
      throw new Error(`发布标签 ${tag} 与 Release tag_name (${release.tag_name}) 不一致`);
    }
  }
  if (requireSemverTag && !SEMVER_TAG_RE.test(release.tag_name)) {
    throw new Error(`Release tag_name 必须使用 v<semver> 格式，当前值：${release.tag_name}`);
  }

  const assetsById = new Map();
  const rewrittenUrls = new Map();
  for (const asset of release.assets) {
    const publicUrl = publicAssetUrl(asset, release.tag_name);
    assetsById.set(String(asset.id), publicUrl);
    rewrittenUrls.set(asset.browser_download_url, publicUrl);
    if (asset.url) rewrittenUrls.set(asset.url, publicUrl);
  }
  const publicAssetUrls = new Set(assetsById.values());
  const expectedReleasePath = `/releases/download/${release.tag_name}/`;
  const rewritten = structuredClone(updater);

  if (typeof release.body === "string" && release.body.trim()) {
    rewritten.notes = release.body.trim();
  }

  for (const [platform, target] of Object.entries(rewritten.platforms)) {
    if (!target?.url) throw new Error(`${platform} 缺少下载地址`);
    if ("signature" in target && (typeof target.signature !== "string" || !target.signature.trim())) {
      throw new Error(`${platform} 签名 (signature) 不能为空`);
    }
    if (requireSignature && (typeof target.signature !== "string" || !target.signature.trim())) {
      throw new Error(`${platform} 缺少有效签名 (signature)`);
    }
    const match = target.url.match(API_ASSET_URL);
    if (match) {
      const publicUrl = assetsById.get(match.groups.id);
      if (!publicUrl) {
        throw new Error(`${platform} 引用了不存在的 Release 资产 ${match.groups.id}`);
      }
      target.url = publicUrl;
    } else if (rewrittenUrls.has(target.url)) {
      target.url = rewrittenUrls.get(target.url);
    }
    if (
      !publicAssetUrls.has(target.url) ||
      !target.url.startsWith("https://github.com/") ||
      !target.url.includes(expectedReleasePath)
    ) {
      throw new Error(`${platform} 不是公开 Release 下载地址：${target.url}`);
    }
  }

  // 兼容 macOS 架构别名 (darwin-aarch64 <-> darwin-aarch64-app, darwin-x86_64 <-> darwin-x86_64-app)
  const platformAliases = [
    ["darwin-aarch64", "darwin-aarch64-app"],
    ["darwin-x86_64", "darwin-x86_64-app"],
  ];
  for (const [p1, p2] of platformAliases) {
    if (rewritten.platforms[p1] && !rewritten.platforms[p2]) {
      rewritten.platforms[p2] = rewritten.platforms[p1];
    } else if (rewritten.platforms[p2] && !rewritten.platforms[p1]) {
      rewritten.platforms[p1] = rewritten.platforms[p2];
    }
  }

  return rewritten;
}

function parseCliArgs(argv) {
  const positional = [];
  let tag = null;
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--tag") {
      tag = argv[i + 1] ?? "";
      i++;
    } else if (arg.startsWith("--tag=")) {
      tag = arg.slice("--tag=".length);
    } else {
      positional.push(arg);
    }
  }
  return { updaterPath: positional[0], releasePath: positional[1], tag };
}

async function main() {
  const { updaterPath, releasePath, tag } = parseCliArgs(process.argv.slice(2));
  if (!updaterPath || !releasePath) {
    throw new Error(
      "用法：node scripts/rewrite-updater-json.mjs <latest.json> <release.json> [--tag <vX.Y.Z>]",
    );
  }
  const updater = JSON.parse(await readFile(updaterPath, "utf8"));
  const release = JSON.parse(await readFile(releasePath, "utf8"));
  const rewritten = rewriteUpdaterUrls(updater, release, {
    requireSignature: true,
    requireSemverTag: true,
    tag,
  });
  await writeFile(updaterPath, `${JSON.stringify(rewritten, null, 2)}\n`, "utf8");
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await main();
}
