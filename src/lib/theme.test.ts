import { beforeEach, describe, expect, it } from "vitest";
import { loadThemeMode, nextThemeMode, resolveIsDark, saveThemeMode } from "./theme";

describe("theme mode helpers", () => {
  beforeEach(() => {
    window.localStorage.clear();
  });

  it("cycles system -> light -> dark -> system", () => {
    expect(nextThemeMode("system")).toBe("light");
    expect(nextThemeMode("light")).toBe("dark");
    expect(nextThemeMode("dark")).toBe("system");
  });

  it("resolves dark flag accurately for explicit and system modes", () => {
    expect(resolveIsDark("dark", false)).toBe(true);
    expect(resolveIsDark("light", true)).toBe(false);
    expect(resolveIsDark("system", true)).toBe(true);
    expect(resolveIsDark("system", false)).toBe(false);
  });

  it("falls back safely to system mode when localStorage contains corrupt theme value (T2-CF01-04)", () => {
    window.localStorage.setItem("offerflow_theme_mode", "neon-corrupt");
    const mode = loadThemeMode();
    expect(mode).toBe("system");
    expect(resolveIsDark(mode, false)).toBe(false);

    saveThemeMode("dark");
    expect(loadThemeMode()).toBe("dark");
  });
});
