import { renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import rawSite from "@/assets/resource/site.json";
import {
  COMMON_CITY_LABELS,
  getCitiesLabelSync,
  getCityLabelSync,
  getLoadedCityCatalog,
  loadFullCityCatalog,
  NATIONWIDE_CITY_CODE,
  needsFullCityCatalog,
  resetCityCatalogCacheForTests,
  useCityLabels,
  type RawSiteNode,
} from "./city-catalog";

describe("city-catalog", () => {
  beforeEach(() => {
    resetCityCatalogCacheForTests();
  });

  afterEach(() => {
    resetCityCatalogCacheForTests();
  });

  it("matches every COMMON_CITY_LABELS entry verbatim against site.json", () => {
    const siteMap = new Map<number, string>([[NATIONWIDE_CITY_CODE, "全国"]]);
    for (const prov of rawSite as RawSiteNode[]) {
      siteMap.set(prov.code, prov.name);
      for (const city of prov.subLevelModelList ?? []) {
        siteMap.set(city.code, city.name);
      }
    }

    const entries = Object.entries(COMMON_CITY_LABELS);
    expect(entries.length).toBeGreaterThanOrEqual(35);

    for (const [codeStr, label] of entries) {
      const code = Number(codeStr);
      expect(siteMap.get(code), `code ${code} (${label}) must match site.json`).toBe(label);
    }

    // Spot-check Tier-1 and major hiring cities synchronously without loading site.json
    expect(getCityLabelSync(NATIONWIDE_CITY_CODE)).toBe("全国");
    expect(getCityLabelSync(101010100)).toBe("北京");
    expect(getCityLabelSync(101020100)).toBe("上海");
    expect(getCityLabelSync(101280100)).toBe("广州");
    expect(getCityLabelSync(101280600)).toBe("深圳");
    expect(getCityLabelSync(101210100)).toBe("杭州");
    expect(getCityLabelSync(101270100)).toBe("成都");
    expect(getLoadedCityCatalog()).toBeNull();
  });

  it("formats single, multi-city, nationwide, and overflow summaries synchronously", () => {
    expect(getCitiesLabelSync(undefined, null)).toBe("全国");
    expect(getCitiesLabelSync([], null)).toBe("全国");
    expect(getCitiesLabelSync([NATIONWIDE_CITY_CODE])).toBe("全国");
    expect(getCitiesLabelSync(undefined, 101280600)).toBe("深圳");
    expect(getCitiesLabelSync([101010100, 101020100])).toBe("北京 · 上海");
    expect(getCitiesLabelSync([101010100, 101020100, 101280600])).toBe("北京 · 上海 · 深圳");
    expect(getCitiesLabelSync([101010100, 101020100, 101280600, 101210100])).toBe(
      "北京 · 上海 · 共 4 城",
    );
    // Deduplicates repeated city codes
    expect(getCitiesLabelSync([101010100, 101010100, 101020100])).toBe("北京 · 上海");
  });

  it("hydrates non-common niche city codes asynchronously via loadFullCityCatalog", async () => {
    const qiqiharCode = 101050200; // 齐齐哈尔
    const mianyangCode = 101270400; // 绵阳

    expect(qiqiharCode in COMMON_CITY_LABELS).toBe(false);
    expect(mianyangCode in COMMON_CITY_LABELS).toBe(false);
    expect(needsFullCityCatalog([101010100, 101020100])).toBe(false);
    expect(needsFullCityCatalog([101010100, qiqiharCode])).toBe(true);

    // Before hydration, falls back cleanly to numeric code
    expect(getCityLabelSync(qiqiharCode)).toBe(String(qiqiharCode));
    expect(getCitiesLabelSync([101010100, qiqiharCode])).toBe(`北京 · ${qiqiharCode}`);

    const [first, second] = await Promise.all([loadFullCityCatalog(), loadFullCityCatalog()]);
    expect(first).toBe(second);
    expect(first.treeOptions[0]).toEqual({ value: NATIONWIDE_CITY_CODE, label: "全国" });
    expect(first.treeOptions.length).toBeGreaterThan(30);

    // After hydration, niche codes resolve to exact names from site.json
    expect(getCityLabelSync(qiqiharCode)).toBe("齐齐哈尔");
    expect(getCityLabelSync(mianyangCode)).toBe("绵阳");
    expect(getCitiesLabelSync([101010100, qiqiharCode])).toBe("北京 · 齐齐哈尔");
    expect(needsFullCityCatalog([mianyangCode])).toBe(false);
  });

  it("useCityLabels renders common cities without loading site.json and auto-hydrates niche codes", async () => {
    const { result, rerender } = renderHook(
      ({ cities, fallbackCity }: { cities?: number[] | null; fallbackCity?: number | null }) =>
        useCityLabels(cities, fallbackCity),
      { initialProps: { cities: [101010100, 101210100], fallbackCity: null } },
    );

    expect(result.current).toBe("北京 · 杭州");
    expect(getLoadedCityCatalog()).toBeNull();

    // Switching to niche cities triggers lazy hydration and updates cleanly
    rerender({ cities: [101050200, 101270400], fallbackCity: null });
    await waitFor(() => {
      expect(result.current).toBe("齐齐哈尔 · 绵阳");
    });
    expect(getLoadedCityCatalog()).not.toBeNull();
  });
});
