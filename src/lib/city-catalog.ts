import { useEffect, useSyncExternalStore } from "react";

export interface CityTreeOption {
  value: number;
  label: string;
  children?: CityTreeOption[];
}

export interface RawSiteNode {
  code: number;
  name: string;
  subLevelModelList?: RawSiteNode[] | null;
}

export interface FullCityCatalog {
  labelsByCode: ReadonlyMap<number, string>;
  treeOptions: CityTreeOption[];
}

export const NATIONWIDE_CITY_CODE = 100010000;

/**
 * Compact static lookup covering 全国 and major hiring hubs in China so the
 * initial workspace boot renders city summaries synchronously without pulling
 * the full 83 KB `site.json` into the entry chunk. Codes match
 * `src/assets/resource/site.json` verbatim.
 */
export const COMMON_CITY_LABELS: Readonly<Record<number, string>> = {
  100010000: "全国",
  // 直辖市
  101010100: "北京",
  101020100: "上海",
  101030100: "天津",
  101040100: "重庆",
  // 珠三角
  101280100: "广州",
  101280600: "深圳",
  101280800: "佛山",
  101281600: "东莞",
  101280700: "珠海",
  // 长三角
  101210100: "杭州",
  101210400: "宁波",
  101210700: "温州",
  101190100: "南京",
  101190400: "苏州",
  101190200: "无锡",
  101191100: "常州",
  101220100: "合肥",
  // 中西部核心城市
  101270100: "成都",
  101200100: "武汉",
  101110100: "西安",
  101250100: "长沙",
  101180100: "郑州",
  101290100: "昆明",
  101300100: "南宁",
  101260100: "贵阳",
  101240100: "南昌",
  101160100: "兰州",
  // 华北 / 山东 / 福建 / 东北 / 海南 / 港澳
  101120200: "青岛",
  101120100: "济南",
  101230200: "厦门",
  101230100: "福州",
  101230500: "泉州",
  101070200: "大连",
  101070100: "沈阳",
  101050100: "哈尔滨",
  101060100: "长春",
  101100100: "太原",
  101090100: "石家庄",
  101310100: "海口",
  101320300: "香港",
};

let cachedCatalog: FullCityCatalog | null = null;
let loadingPromise: Promise<FullCityCatalog> | null = null;
const listeners = new Set<() => void>();

function notifyCatalogListeners(): void {
  for (const listener of listeners) {
    listener();
  }
}

function subscribeCityCatalog(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function buildCityCatalog(rawSite: readonly RawSiteNode[]): FullCityCatalog {
  const labelsByCode = new Map<number, string>([[NATIONWIDE_CITY_CODE, "全国"]]);
  const treeOptions: CityTreeOption[] = [{ value: NATIONWIDE_CITY_CODE, label: "全国" }];

  for (const prov of rawSite) {
    labelsByCode.set(prov.code, prov.name);
    const children = prov.subLevelModelList?.map((city) => {
      labelsByCode.set(city.code, city.name);
      return {
        value: city.code,
        label: city.name,
      };
    });
    treeOptions.push({
      value: prov.code,
      label: prov.name,
      children,
    });
  }

  return { labelsByCode, treeOptions };
}

export function hydrateCityCatalog(rawSite: readonly RawSiteNode[]): FullCityCatalog {
  if (!cachedCatalog) {
    cachedCatalog = buildCityCatalog(rawSite);
    notifyCatalogListeners();
  }
  return cachedCatalog;
}

export function getLoadedCityCatalog(): FullCityCatalog | null {
  return cachedCatalog;
}

export function loadFullCityCatalog(): Promise<FullCityCatalog> {
  if (cachedCatalog) return Promise.resolve(cachedCatalog);
  if (!loadingPromise) {
    loadingPromise = import("@/assets/resource/site.json")
      .then((mod) => {
        const raw = (mod.default ?? mod) as RawSiteNode[];
        cachedCatalog = buildCityCatalog(raw);
        notifyCatalogListeners();
        return cachedCatalog;
      })
      .catch((error) => {
        loadingPromise = null;
        throw error;
      });
  }
  return loadingPromise;
}

export function resetCityCatalogCacheForTests(): void {
  cachedCatalog = null;
  loadingPromise = null;
}

export function resolveEffectiveCityCodes(
  cities?: number[] | null,
  fallbackCity?: number | null,
): number[] {
  return cities && cities.length > 0
    ? cities
    : fallbackCity && fallbackCity > 0
      ? [fallbackCity]
      : [];
}

export function needsFullCityCatalog(codes: readonly (number | null | undefined)[]): boolean {
  if (cachedCatalog) return false;
  return codes.some(
    (code) =>
      typeof code === "number" &&
      Number.isFinite(code) &&
      code > 0 &&
      code !== NATIONWIDE_CITY_CODE &&
      !(code in COMMON_CITY_LABELS),
  );
}

export function getCityLabelSync(code: number | null | undefined): string {
  if (!code || !Number.isFinite(code) || code <= 0) return "全国";
  if (code === NATIONWIDE_CITY_CODE) return "全国";
  const fullLabel = cachedCatalog?.labelsByCode.get(code);
  if (fullLabel) return fullLabel;
  const commonLabel = COMMON_CITY_LABELS[code];
  if (commonLabel) return commonLabel;
  return String(code);
}

export function getCitiesLabelSync(
  cities?: number[] | null,
  fallbackCity?: number | null,
): string {
  const effective = resolveEffectiveCityCodes(cities, fallbackCity);
  if (
    effective.length === 0 ||
    (effective.length === 1 && effective[0] === NATIONWIDE_CITY_CODE)
  ) {
    return "全国";
  }
  const labels = Array.from(new Set(effective.map((code) => getCityLabelSync(code))));
  if (labels.length <= 3) return labels.join(" · ");
  return `${labels.slice(0, 2).join(" · ")} · 共 ${labels.length} 城`;
}

/**
 * Resolves city summary labels synchronously for common cities and lazily
 * hydrates `site.json` only when a configured city code is absent from
 * `COMMON_CITY_LABELS`.
 */
export function useCityLabels(
  cities?: number[] | null,
  fallbackCity?: number | null,
): string {
  const catalog = useSyncExternalStore(
    subscribeCityCatalog,
    getLoadedCityCatalog,
    getLoadedCityCatalog,
  );
  const effective = resolveEffectiveCityCodes(cities, fallbackCity);
  const needsHydration = !catalog && needsFullCityCatalog(effective);

  useEffect(() => {
    if (!needsHydration) return;
    void loadFullCityCatalog().catch(() => {
      // Keep numeric fallback if lazy city catalog fails to load.
    });
  }, [needsHydration]);

  return getCitiesLabelSync(cities, fallbackCity);
}
