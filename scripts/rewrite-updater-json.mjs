import { mkdir, readFile, writeFile } from "node:fs/promises";
import { dirname } from "node:path";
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

function sanitizeGitHubAssetName(name) {
  return name
    .trim()
    .replace(/[^a-zA-Z0-9_-]/g, ".")
    .replace(/\.\./g, ".");
}

function basenameCrossPlatform(filePath) {
  const normalized = String(filePath).replace(/\\/g, "/");
  const lastSlash = normalized.lastIndexOf("/");
  return lastSlash >= 0 ? normalized.slice(lastSlash + 1) : normalized;
}

export function resolveReleasedAssetName({
  sigPath,
  sigExt,
  productName,
  version,
  assetArch,
}) {
  if (!sigPath || typeof sigPath !== "string" || !sigPath.endsWith(".sig")) {
    throw new Error(`签名文件路径无效：${String(sigPath)}`);
  }
  if (sigExt === ".app.tar.gz.sig" || sigPath.endsWith(".app.tar.gz.sig")) {
    if (!productName || !version || !assetArch) {
      throw new Error("生成 macOS updater 资产名称需要 productName、version 与 assetArch");
    }
    return sanitizeGitHubAssetName(`${productName}_${version}_${assetArch}.app.tar.gz`);
  }
  const sigBase = basenameCrossPlatform(sigPath);
  return sanitizeGitHubAssetName(sigBase.slice(0, -".sig".length));
}

export function buildPlatformUpdaterManifest({
  version,
  tag,
  repo,
  platform,
  bundle,
  signature,
  assetName,
  pubDate = new Date().toISOString(),
}) {
  if (!version || typeof version !== "string" || !version.trim()) {
    throw new Error("生成平台 updater manifest 缺少 version");
  }
  if (!tag || typeof tag !== "string" || !SEMVER_TAG_RE.test(tag)) {
    throw new Error(`发布标签必须使用 v<semver> 格式，当前值：${String(tag)}`);
  }
  if (!repo || typeof repo !== "string" || !/^[^/\s]+\/[^/\s]+$/.test(repo)) {
    throw new Error(`GitHub 仓库格式无效：${String(repo)}`);
  }
  if (!platform || typeof platform !== "string" || !platform.trim()) {
    throw new Error("生成平台 updater manifest 缺少 platform");
  }
  if (typeof signature !== "string" || !signature.trim()) {
    throw new Error(`${platform} 签名 (signature) 不能为空`);
  }
  if (!assetName || typeof assetName !== "string" || !assetName.trim()) {
    throw new Error(`${platform} 缺少 updater 资产文件名`);
  }

  const normalizedPlatform = platform.trim();
  const url = `https://github.com/${repo}/releases/download/${encodeURIComponent(tag)}/${encodeURIComponent(assetName.trim())}`;
  const entry = {
    signature: signature.trim(),
    url,
  };
  const platforms = {
    [normalizedPlatform]: { ...entry },
  };
  if (bundle && typeof bundle === "string" && bundle.trim()) {
    platforms[`${normalizedPlatform}-${bundle.trim()}`] = { ...entry };
  }

  return {
    version: version.trim(),
    pub_date: pubDate,
    platforms,
  };
}

export function mergeUpdaterManifests(manifests) {
  if (!Array.isArray(manifests) || manifests.length === 0) {
    throw new Error("合并模式至少需要一个 updater manifest 文件");
  }

  let version;
  let notes;
  let pubDate;
  let pubDateMs = Number.NEGATIVE_INFINITY;
  const platforms = {};

  for (let idx = 0; idx < manifests.length; idx++) {
    const manifest = manifests[idx];
    if (
      !manifest ||
      typeof manifest !== "object" ||
      !manifest.platforms ||
      typeof manifest.platforms !== "object" ||
      Array.isArray(manifest.platforms)
    ) {
      throw new Error(`第 ${idx + 1} 个 updater manifest 缺少有效 platforms`);
    }

    if (typeof manifest.version === "string" && manifest.version.trim()) {
      const currentVersion = manifest.version.trim();
      if (version !== undefined && version !== currentVersion) {
        throw new Error(
          `待合并的 updater manifest 版本不一致：${version} vs ${currentVersion}`,
        );
      }
      version = currentVersion;
    }

    if (notes === undefined && typeof manifest.notes === "string" && manifest.notes.trim()) {
      notes = manifest.notes;
    }

    if (typeof manifest.pub_date === "string" && manifest.pub_date.trim()) {
      const parsedMs = Date.parse(manifest.pub_date);
      if (pubDate === undefined || (!Number.isNaN(parsedMs) && parsedMs >= pubDateMs)) {
        pubDate = manifest.pub_date;
        pubDateMs = Number.isNaN(parsedMs) ? pubDateMs : parsedMs;
      }
    }

    for (const [platform, entry] of Object.entries(manifest.platforms)) {
      if (!entry || typeof entry !== "object") {
        throw new Error(`平台 ${platform} 的 updater 条目格式无效`);
      }
      const cloned = structuredClone(entry);
      if (Object.hasOwn(platforms, platform)) {
        const existing = platforms[platform];
        if (existing.url !== cloned.url || existing.signature !== cloned.signature) {
          throw new Error(`平台 ${platform} 在多个 updater manifest 中存在冲突定义`);
        }
        continue;
      }
      platforms[platform] = cloned;
    }
  }

  const merged = {};
  if (version !== undefined) merged.version = version;
  if (notes !== undefined) merged.notes = notes;
  if (pubDate !== undefined) merged.pub_date = pubDate;
  merged.platforms = platforms;
  return merged;
}

export function rewriteUpdaterUrls(updater, release, options = {}) {
  const {
    requireSignature = false,
    requireSemverTag = false,
    tag = null,
    requirePlatforms = [],
  } = options;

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
  const expectedReleasePath = `/releases/download/${encodeURIComponent(release.tag_name)}/`;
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
      rewritten.platforms[p2] = structuredClone(rewritten.platforms[p1]);
    } else if (rewritten.platforms[p2] && !rewritten.platforms[p1]) {
      rewritten.platforms[p1] = structuredClone(rewritten.platforms[p2]);
    }
  }

  if (Array.isArray(requirePlatforms) && requirePlatforms.length > 0) {
    const missing = [];
    for (const platform of requirePlatforms) {
      const entry = rewritten.platforms[platform];
      if (!entry || typeof entry.url !== "string" || !entry.url.trim()) {
        missing.push(platform);
      } else if (
        requireSignature &&
        (typeof entry.signature !== "string" || !entry.signature.trim())
      ) {
        missing.push(platform);
      }
    }
    if (missing.length > 0) {
      throw new Error(`latest.json 缺少必需平台条目：${missing.join(", ")}`);
    }
  }

  return rewritten;
}

function splitCsv(value) {
  return String(value)
    .split(",")
    .map((item) => item.trim())
    .filter(Boolean);
}

function readFlagValue(argv, index, flagName) {
  const arg = argv[index];
  const prefix = `${flagName}=`;
  if (arg.startsWith(prefix)) {
    return { value: arg.slice(prefix.length), nextIndex: index };
  }
  return { value: argv[index + 1] ?? "", nextIndex: index + 1 };
}

function parseCliArgs(argv) {
  const positional = [];
  let tag = null;
  let hasRequirePlatforms = false;
  const requirePlatforms = [];
  let hasMerge = false;
  const mergeFiles = [];
  let emitFragment = null;
  let version = null;
  let repo = null;
  let platform = null;
  let bundle = null;
  let sigExt = null;
  let assetArch = null;
  let artifactPaths = null;
  let tauriConfig = null;

  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--tag" || arg.startsWith("--tag=")) {
      const parsed = readFlagValue(argv, i, "--tag");
      tag = parsed.value;
      i = parsed.nextIndex;
    } else if (
      arg === "--require-platforms" ||
      arg.startsWith("--require-platforms=")
    ) {
      const parsed = readFlagValue(argv, i, "--require-platforms");
      hasRequirePlatforms = true;
      requirePlatforms.push(...splitCsv(parsed.value));
      i = parsed.nextIndex;
    } else if (arg === "--merge" || arg.startsWith("--merge=")) {
      const parsed = readFlagValue(argv, i, "--merge");
      hasMerge = true;
      mergeFiles.push(...splitCsv(parsed.value));
      i = parsed.nextIndex;
    } else if (arg === "--emit-fragment" || arg.startsWith("--emit-fragment=")) {
      const parsed = readFlagValue(argv, i, "--emit-fragment");
      emitFragment = parsed.value;
      i = parsed.nextIndex;
    } else if (arg === "--version" || arg.startsWith("--version=")) {
      const parsed = readFlagValue(argv, i, "--version");
      version = parsed.value;
      i = parsed.nextIndex;
    } else if (arg === "--repo" || arg.startsWith("--repo=")) {
      const parsed = readFlagValue(argv, i, "--repo");
      repo = parsed.value;
      i = parsed.nextIndex;
    } else if (arg === "--platform" || arg.startsWith("--platform=")) {
      const parsed = readFlagValue(argv, i, "--platform");
      platform = parsed.value;
      i = parsed.nextIndex;
    } else if (arg === "--bundle" || arg.startsWith("--bundle=")) {
      const parsed = readFlagValue(argv, i, "--bundle");
      bundle = parsed.value;
      i = parsed.nextIndex;
    } else if (arg === "--sig-ext" || arg.startsWith("--sig-ext=")) {
      const parsed = readFlagValue(argv, i, "--sig-ext");
      sigExt = parsed.value;
      i = parsed.nextIndex;
    } else if (arg === "--asset-arch" || arg.startsWith("--asset-arch=")) {
      const parsed = readFlagValue(argv, i, "--asset-arch");
      assetArch = parsed.value;
      i = parsed.nextIndex;
    } else if (arg === "--artifact-paths" || arg.startsWith("--artifact-paths=")) {
      const parsed = readFlagValue(argv, i, "--artifact-paths");
      artifactPaths = parsed.value;
      i = parsed.nextIndex;
    } else if (arg === "--tauri-config" || arg.startsWith("--tauri-config=")) {
      const parsed = readFlagValue(argv, i, "--tauri-config");
      tauriConfig = parsed.value;
      i = parsed.nextIndex;
    } else if (arg.startsWith("--")) {
      throw new Error(`未知参数：${arg}`);
    } else {
      positional.push(arg);
    }
  }

  return {
    updaterPath: positional[0],
    releasePath: positional[1],
    tag,
    hasRequirePlatforms,
    requirePlatforms,
    hasMerge,
    mergeFiles,
    emitFragment,
    version,
    repo,
    platform,
    bundle,
    sigExt,
    assetArch,
    artifactPaths,
    tauriConfig,
  };
}

async function runEmitFragment(args) {
  const outPath = args.emitFragment;
  if (!outPath) {
    throw new Error("--emit-fragment 需要指定输出文件路径");
  }
  const tauriConfPath = args.tauriConfig || "src-tauri/tauri.conf.json";
  const tauriConf = JSON.parse(await readFile(tauriConfPath, "utf8"));
  const productName = tauriConf.productName;
  const version = args.version || process.env.APP_VERSION || tauriConf.version;
  const tag = args.tag || process.env.RELEASE_TAG;
  const repo = args.repo || process.env.GH_REPO;
  const platform = args.platform || process.env.UPDATER_PLATFORM;
  const bundle = args.bundle || process.env.UPDATER_BUNDLE || "";
  const sigExt = args.sigExt || process.env.SIG_EXT || ".sig";
  const assetArch = args.assetArch || process.env.ASSET_ARCH || "";
  const rawArtifactPaths = args.artifactPaths || process.env.ARTIFACT_PATHS;

  if (!rawArtifactPaths) {
    throw new Error("缺少 ARTIFACT_PATHS（tauri-action artifactPaths 输出）");
  }
  const parsedPaths = JSON.parse(rawArtifactPaths);
  if (!Array.isArray(parsedPaths)) {
    throw new Error("ARTIFACT_PATHS 必须为 JSON 数组");
  }
  const matchingSigs = parsedPaths.filter(
    (item) => typeof item === "string" && item.endsWith(sigExt),
  );
  if (matchingSigs.length !== 1) {
    throw new Error(
      `预期找到 1 个匹配 ${sigExt} 的签名文件，实际找到 ${matchingSigs.length} 个`,
    );
  }

  const sigPath = matchingSigs[0];
  const signature = await readFile(sigPath, "utf8");
  const assetName = resolveReleasedAssetName({
    sigPath,
    sigExt,
    productName,
    version,
    assetArch,
  });
  const fragment = buildPlatformUpdaterManifest({
    version,
    tag,
    repo,
    platform,
    bundle,
    signature,
    assetName,
  });

  await mkdir(dirname(outPath), { recursive: true });
  await writeFile(outPath, `${JSON.stringify(fragment, null, 2)}\n`, "utf8");
}

async function main() {
  const args = parseCliArgs(process.argv.slice(2));
  if (args.emitFragment !== null) {
    await runEmitFragment(args);
    return;
  }

  if (args.hasRequirePlatforms && args.requirePlatforms.length === 0) {
    throw new Error("--require-platforms 至少需要指定一个平台标识");
  }
  if (args.hasMerge && args.mergeFiles.length === 0) {
    throw new Error("--merge 至少需要指定一个 updater manifest 文件");
  }

  const { updaterPath, releasePath, tag, requirePlatforms, hasMerge, mergeFiles } = args;
  if (!updaterPath || !releasePath) {
    throw new Error(
      "用法：node scripts/rewrite-updater-json.mjs <latest.json> <release.json> [--merge <file1,file2,...>] [--tag <vX.Y.Z>] [--require-platforms <p1,p2,...>]",
    );
  }

  const updater = hasMerge
    ? mergeUpdaterManifests(
        await Promise.all(
          mergeFiles.map(async (file) => JSON.parse(await readFile(file, "utf8"))),
        ),
      )
    : JSON.parse(await readFile(updaterPath, "utf8"));
  const release = JSON.parse(await readFile(releasePath, "utf8"));
  const rewritten = rewriteUpdaterUrls(updater, release, {
    requireSignature: true,
    requireSemverTag: true,
    tag,
    requirePlatforms,
  });
  await mkdir(dirname(updaterPath), { recursive: true });
  await writeFile(updaterPath, `${JSON.stringify(rewritten, null, 2)}\n`, "utf8");
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  await main();
}
