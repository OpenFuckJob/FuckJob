import { readFile } from "node:fs/promises";

const SEMVER_RE = /^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/;
const arg = process.argv[2] ?? process.env.GITHUB_REF_NAME;
const syncOnly = arg === "--sync";

const packageJson = JSON.parse(await readFile("package.json", "utf8"));
const tauriConfig = JSON.parse(await readFile("src-tauri/tauri.conf.json", "utf8"));
const cargoToml = await readFile("src-tauri/Cargo.toml", "utf8");
const cargoVersion = cargoToml.match(/^\s*version\s*=\s*"([^"]+)"/m)?.[1];

const versions = {
  "package.json": packageJson.version,
  "src-tauri/tauri.conf.json": tauriConfig.version,
  "src-tauri/Cargo.toml": cargoVersion,
};

if (syncOnly) {
  const invalid = Object.entries(versions).filter(
    ([, version]) => typeof version !== "string" || !SEMVER_RE.test(version),
  );
  if (invalid.length > 0) {
    console.error("应用版本号必须为合法 semver 格式：");
    for (const [file, version] of Object.entries(versions)) {
      console.error(`- ${file}: ${version ?? "<missing>"}`);
    }
    process.exit(1);
  }
  const expected = versions["package.json"];
  const mismatches = Object.entries(versions).filter(([, version]) => version !== expected);
  if (mismatches.length > 0) {
    console.error("应用多处版本号不一致：");
    for (const [file, version] of Object.entries(versions)) {
      console.error(`- ${file}: ${version ?? "<missing>"}`);
    }
    process.exit(1);
  }
  console.log(`应用版本一致性校验通过：v${expected}`);
  process.exit(0);
}

const tag = arg;
if (!tag || !/^v\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/.test(tag)) {
  console.error(`发布标签必须使用 v<semver> 格式，当前值：${tag ?? "<empty>"}`);
  process.exit(1);
}

const expected = tag.slice(1);
const mismatches = Object.entries(versions).filter(([, version]) => version !== expected);

if (mismatches.length > 0) {
  console.error(`标签 ${tag} 与应用版本不一致：`);
  for (const [file, version] of Object.entries(versions)) {
    console.error(`- ${file}: ${version ?? "<missing>"}`);
  }
  process.exit(1);
}

console.log(`发布版本校验通过：${tag}`);
