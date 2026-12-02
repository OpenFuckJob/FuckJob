import * as tauriCore from "@tauri-apps/api/core";
import { save } from "@tauri-apps/plugin-dialog";
import { commandErrorMessage, type CommandResult } from "@/types/command";

export interface ExportFileFilter {
  name: string;
  extensions: string[];
}

export interface ExportTextFileOptions {
  defaultFilename: string;
  content: string;
  mimeType?: string;
  filters?: ExportFileFilter[];
}

export type ExportTextFileResult = "saved" | "cancelled";

function isTauriRuntime(): boolean {
  if (typeof tauriCore.isTauri === "function") {
    return tauriCore.isTauri();
  }
  return Boolean(
    (globalThis as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__,
  );
}

/**
 * Exports a UTF-8 text file reliably across both desktop WKWebView and Web runtimes.
 *
 * - In Tauri: opens the native Save dialog and writes via `write_export_text_file` IPC.
 * - In browser/test environments: falls back to an `<a download href="blob:...">` download.
 */
export async function exportTextFile(
  options: ExportTextFileOptions,
): Promise<ExportTextFileResult> {
  const { defaultFilename, content, mimeType = "text/plain;charset=utf-8", filters } = options;

  if (isTauriRuntime()) {
    const selectedPath = await save({
      defaultPath: defaultFilename,
      filters,
    });
    if (typeof selectedPath !== "string" || !selectedPath.trim()) {
      return "cancelled";
    }
    const result = await tauriCore.invoke<CommandResult<null>>("write_export_text_file", {
      path: selectedPath,
      content,
    });
    if (!result?.success) {
      throw new Error(commandErrorMessage(result?.error, "保存文件失败"));
    }
    return "saved";
  }

  if (
    typeof document === "undefined" ||
    typeof Blob === "undefined" ||
    typeof URL === "undefined" ||
    typeof URL.createObjectURL !== "function"
  ) {
    throw new Error("当前环境不支持导出文件");
  }

  const blob = new Blob([content], { type: mimeType });
  const objectUrl = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = objectUrl;
  anchor.download = defaultFilename;
  anchor.style.display = "none";
  document.body.appendChild(anchor);
  anchor.click();
  document.body.removeChild(anchor);

  if (typeof URL.revokeObjectURL === "function") {
    setTimeout(() => URL.revokeObjectURL(objectUrl), 1000);
  }
  return "saved";
}
