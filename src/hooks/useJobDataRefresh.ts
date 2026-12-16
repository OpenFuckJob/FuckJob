import { useEffect, useRef } from "react";
import { listen } from "@tauri-apps/api/event";

export interface UseJobDataRefreshOptions {
  enabled?: boolean;
}

/** Refresh stored data after writes, including writes from another app process. */
export function useJobDataRefresh(
  refresh: () => Promise<unknown>,
  intervalMs = 3000,
  options?: UseJobDataRefreshOptions,
) {
  const enabled = options?.enabled ?? true;
  const callback = useRef(refresh);
  const enabledRef = useRef(enabled);
  const wakeRef = useRef<() => void>(() => {});

  useEffect(() => {
    callback.current = refresh;
    enabledRef.current = enabled;
  }, [enabled, refresh]);

  useEffect(() => {
    let disposed = false;
    let pending = false;
    let dirty = false;
    const run = async () => {
      if (disposed || !enabledRef.current || document.hidden) return;
      if (pending) {
        dirty = true;
        return;
      }
      pending = true;
      try {
        await callback.current();
      } catch {
        /* Existing page error handling remains responsible. */
      } finally {
        pending = false;
        if (dirty) {
          dirty = false;
          if (!disposed && enabledRef.current && !document.hidden) {
            void run();
          }
        }
      }
    };
    const wake = () => {
      void run();
    };
    wakeRef.current = wake;
    const unsubscribe = listen("job-data-changed", wake).catch(() => null);
    window.addEventListener("focus", wake);
    document.addEventListener("visibilitychange", wake);
    return () => {
      disposed = true;
      wakeRef.current = () => {};
      window.removeEventListener("focus", wake);
      document.removeEventListener("visibilitychange", wake);
      void unsubscribe.then((unlisten) => unlisten?.());
    };
  }, []);

  useEffect(() => {
    if (!enabled) return;
    let timer: number | undefined;
    const stopTimer = () => {
      if (timer !== undefined) {
        window.clearInterval(timer);
        timer = undefined;
      }
    };
    const startTimer = () => {
      stopTimer();
      if (document.hidden) return;
      timer = window.setInterval(() => {
        if (!document.hidden) {
          wakeRef.current();
        }
      }, intervalMs);
    };
    const handleVisibility = () => {
      if (document.hidden) {
        stopTimer();
      } else {
        startTimer();
      }
    };
    startTimer();
    document.addEventListener("visibilitychange", handleVisibility);
    return () => {
      stopTimer();
      document.removeEventListener("visibilitychange", handleVisibility);
    };
  }, [enabled, intervalMs]);
}
