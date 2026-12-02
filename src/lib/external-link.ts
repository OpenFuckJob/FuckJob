import { invoke, isTauri } from "@tauri-apps/api/core";
import type { CommandResult } from "@/types/command";

export function isSafeExternalUrl(raw: string): boolean {
  const trimmed = raw.trim();
  if (!trimmed) return false;
  try {
    const parsed = new URL(trimmed);
    return parsed.protocol === "http:" || parsed.protocol === "https:";
  } catch {
    return false;
  }
}

export async function openExternalUrl(raw: string): Promise<boolean> {
  if (!isSafeExternalUrl(raw)) return false;
  const url = raw.trim();

  if (isTauri()) {
    try {
      const res = await invoke<CommandResult<null>>("open_external_url", { url });
      return Boolean(res?.success);
    } catch {
      return false;
    }
  }

  window.open(url, "_blank", "noopener,noreferrer");
  return true;
}
