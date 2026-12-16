import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { exportAppConfig, importAppConfig, loadAppConfig, saveAppConfig } from "@/lib/tauriConfig";
import { getAppConfigSaveValidationError, type AppRuntimeConfig, type StatusKind } from "@/types/app-config";

const errorMessage = (error: unknown) => error instanceof Error ? error.message : "操作失败";

export type AppConfigSaveInput =
  | AppRuntimeConfig
  | ((current: AppRuntimeConfig) => AppRuntimeConfig);

export function useAppConfig() {
  const [config, setConfig] = useState<AppRuntimeConfig | null>(null);
  const [status, setStatus] = useState<StatusKind>("loading");
  const [message, setMessage] = useState("");
  const [snapshotVersion, setSnapshotVersion] = useState(0);

  const configRef = useRef<AppRuntimeConfig | null>(null);
  const savedConfigRef = useRef<AppRuntimeConfig | null>(null);
  const savedSnapshot = useRef("");
  const saveSeqRef = useRef(0);
  const loadEpochRef = useRef(0);
  const activeSaveRef = useRef<Promise<void> | null>(null);

  const dirty = useMemo(() => {
    if (!config) return false;
    if (config === savedConfigRef.current) return false;
    return JSON.stringify(config) !== savedSnapshot.current;
  }, [config, snapshotVersion]);

  const configValidationError = useMemo(
    () => (config ? getAppConfigSaveValidationError(config) : null),
    [config],
  );
  const validationMessage = configValidationError
    ? dirty
      ? `配置未保存：${configValidationError}`
      : `配置异常：${configValidationError}；修正后自动保存`
    : "";

  const commitLoadedConfig = useCallback((value: AppRuntimeConfig) => {
    savedSnapshot.current = JSON.stringify(value);
    savedConfigRef.current = value;
    configRef.current = value;
    setConfig(value);
    setSnapshotVersion((v) => v + 1);
  }, []);

  const load = useCallback(async () => {
    const epoch = ++loadEpochRef.current;
    saveSeqRef.current += 1;
    setStatus("loading");
    try {
      const value = await loadAppConfig();
      if (loadEpochRef.current !== epoch) return;
      commitLoadedConfig(value);
      setStatus("idle");
      setMessage("");
    } catch (error) {
      if (loadEpochRef.current !== epoch) return;
      setStatus("error");
      setMessage(errorMessage(error));
    }
  }, [commitLoadedConfig]);

  useEffect(() => {
    void load();
  }, [load]);

  const updateConfig = useCallback((update: (current: AppRuntimeConfig) => AppRuntimeConfig) => {
    const current = configRef.current;
    if (!current) return;
    const next = update(current);
    configRef.current = next;
    setConfig(next);
    setStatus((s) => (s === "loading" ? s : "idle"));
    setMessage("");
  }, []);

  const save = useCallback(async (nextConfig?: AppConfigSaveInput): Promise<boolean> => {
    const currentNow = configRef.current;
    const isUpdater = typeof nextConfig === "function";

    // Fast synchronous validation when no updater is used and payload is already known
    if (!isUpdater) {
      const candidate = nextConfig ?? currentNow;
      if (!candidate) return false;
      const validationError = getAppConfigSaveValidationError(candidate);
      if (validationError) {
        setStatus("error");
        setMessage(`配置未保存：${validationError}`);
        return false;
      }
    } else if (!currentNow) {
      return false;
    }

    const seq = ++saveSeqRef.current;
    const epoch = loadEpochRef.current;
    setStatus("loading");

    const run = async (): Promise<boolean> => {
      if (loadEpochRef.current !== epoch) return false;
      const base = configRef.current;
      if (!base) return false;

      const value = isUpdater ? nextConfig(base) : (nextConfig ?? base);
      const validationError = getAppConfigSaveValidationError(value);
      if (validationError) {
        if (loadEpochRef.current === epoch && saveSeqRef.current === seq) {
          setStatus("error");
          setMessage(`配置未保存：${validationError}`);
        }
        return false;
      }

      const configAtSaveStart = base;
      try {
        // 用后端落盘后的那份而不是提交的那份：保存路径上会做迁移、夹取上下界、
        // 补生成拟人化的人格种子。拿旧值当已保存快照的话，下次保存又原样提交一遍，
        // 种子于是每存一次换一个，拟人化的「当天节奏稳定」就不成立了
        const saved = await saveAppConfig(value);
        if (loadEpochRef.current !== epoch) return false;

        savedSnapshot.current = JSON.stringify(saved);
        savedConfigRef.current = saved;
        setSnapshotVersion((v) => v + 1);

        // 保存期间用户可能又改了别处，这时不能拿回包覆盖他正在编辑的内容；
        // 若本次是函数式合并（如一键应用优化建议），则在最新状态上重放变更避免丢失。
        // 同步更新 configRef，确保队列中紧接着执行的下一次 save 能立刻基于最新配置合并。
        const latestBeforeApply = configRef.current;
        const nextConfigState =
          latestBeforeApply === configAtSaveStart
            ? saved
            : isUpdater && latestBeforeApply
              ? nextConfig(latestBeforeApply)
              : latestBeforeApply;
        configRef.current = nextConfigState;
        setConfig(nextConfigState);

        if (saveSeqRef.current === seq) {
          setStatus("saved");
          setMessage("配置已保存");
        }
        return true;
      } catch (error) {
        if (loadEpochRef.current === epoch && saveSeqRef.current === seq) {
          setStatus("error");
          setMessage(errorMessage(error));
        }
        return false;
      }
    };

    const prevActive = activeSaveRef.current;
    const resultPromise = prevActive ? prevActive.then(run, run) : run();
    const donePromise = resultPromise.then(
      () => undefined,
      () => undefined,
    );
    activeSaveRef.current = donePromise;
    void donePromise.finally(() => {
      if (activeSaveRef.current === donePromise) {
        activeSaveRef.current = null;
      }
    });
    return resultPromise;
  }, []);

  const importConfig = useCallback(async (path: string) => {
    const epoch = ++loadEpochRef.current;
    saveSeqRef.current += 1;
    setStatus("loading");
    try {
      const value = await importAppConfig(path);
      if (loadEpochRef.current !== epoch) return;
      commitLoadedConfig(value);
      setStatus("saved");
      setMessage("配置已导入");
    } catch (error) {
      if (loadEpochRef.current !== epoch) return;
      setStatus("error");
      setMessage(errorMessage(error));
    }
  }, [commitLoadedConfig]);

  const exportConfig = useCallback(async (path: string) => {
    const current = configRef.current;
    if (!current) return;
    setStatus("loading");
    try {
      await exportAppConfig(path, current);
      setStatus("saved");
      setMessage("配置已导出");
    } catch (error) {
      setStatus("error");
      setMessage(errorMessage(error));
    }
  }, []);

  return {
    config,
    status: configValidationError ? ("error" as const) : status,
    message: validationMessage || message,
    dirty,
    load,
    save,
    importConfig,
    exportConfig,
    updateConfig,
  };
}
