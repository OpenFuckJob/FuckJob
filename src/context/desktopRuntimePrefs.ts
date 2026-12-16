import { createContext, useContext } from "react";

export interface DesktopRuntimePrefsValue {
  desktopNotificationsEnabled: boolean;
  closeToTray: boolean;
  updateDesktopPrefs: (next: {
    desktop_notifications_enabled?: boolean;
    close_to_tray?: boolean;
  }) => void;
}

export const DesktopRuntimePrefsContext =
  createContext<DesktopRuntimePrefsValue | null>(null);

export function useDesktopRuntimePrefs(): DesktopRuntimePrefsValue | null {
  return useContext(DesktopRuntimePrefsContext);
}
