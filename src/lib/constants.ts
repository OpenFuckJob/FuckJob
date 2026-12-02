import conditions from "@/assets/resource/conditions.json";
import industry from "@/assets/resource/industry.simple.json";
import site from "@/assets/resource/site.json";

export interface Option {
  code: number;
  name: string;
}

export const experienceOptions: Option[] = conditions.experienceList;
export const salaryOptions: Option[] = conditions.salaryList;
export const stageOptions: Option[] = conditions.stageList;
export const scaleOptions: Option[] = conditions.scaleList;
export const degreeOptions: Option[] = conditions.degreeList;
export const jobTypeOptions: Option[] = conditions.jobTypeList;

export interface TreeOption {
  value: number;
  label: string;
  children?: TreeOption[];
}

export const industryTreeOptions: TreeOption[] = industry.map((cat) => ({
  value: cat.code,
  label: cat.name,
  children: cat.subLevelModelList.map((sub) => ({
    value: sub.code,
    label: sub.name,
  })),
}));

export const nationwideCityCode = 100010000;

export const cityTreeOptions: TreeOption[] = [
  { value: nationwideCityCode, label: "全国" },
  ...site.map((prov) => ({
    value: prov.code,
    label: prov.name,
    children: prov.subLevelModelList?.map((city) => ({
      value: city.code,
      label: city.name,
      // Note: Some cities might have further sub-levels in a full site.json,
      // but based on current read, we're handling 2 levels.
    })),
  })),
];

export function findCityPath(code: number | null | undefined): number[] | undefined {
  if (!code) return undefined;
  if (code === nationwideCityCode) return [nationwideCityCode];
  for (const prov of cityTreeOptions) {
    if (prov.value === code) return [prov.value];
    const city = prov.children?.find((item) => item.value === code);
    if (city) return [prov.value, city.value];
  }
  return undefined;
}

export function findCityPaths(
  codes: number[] | null | undefined,
  fallbackCity?: number | null,
): number[][] {
  const effective =
    codes && codes.length > 0
      ? codes
      : fallbackCity && fallbackCity > 0
        ? [fallbackCity]
        : [];
  const paths: number[][] = [];
  const seen = new Set<number>();
  for (const code of effective) {
    if (!Number.isFinite(code) || code <= 0 || seen.has(code)) continue;
    seen.add(code);
    const path = findCityPath(code);
    if (path) paths.push(path);
  }
  return paths;
}

export function normalizeCityCascaderChange(
  paths: Array<Array<string | number>> | undefined,
  previousCodes: number[] = [],
): number[] {
  if (!paths || paths.length === 0) return [];
  const collected: number[] = [];
  const seen = new Set<number>();
  const pushCode = (code: number) => {
    if (!Number.isFinite(code) || code <= 0 || seen.has(code)) return;
    seen.add(code);
    collected.push(code);
  };

  for (const path of paths) {
    if (!path || path.length === 0) continue;
    const leaf = Number(path[path.length - 1]);
    if (!Number.isFinite(leaf) || leaf <= 0) continue;
    if (leaf === nationwideCityCode) {
      pushCode(nationwideCityCode);
      continue;
    }
    const prov = cityTreeOptions.find((item) => item.value === leaf);
    if (prov?.children && prov.children.length > 0) {
      for (const child of prov.children) {
        pushCode(child.value);
      }
    } else {
      pushCode(leaf);
    }
  }

  if (collected.includes(nationwideCityCode) && collected.length > 1) {
    const hadNationwide = previousCodes.includes(nationwideCityCode);
    return hadNationwide
      ? collected.filter((code) => code !== nationwideCityCode)
      : [nationwideCityCode];
  }

  return collected;
}

export function getCityLabel(code: number | null | undefined): string {
  if (!code) return "全国";
  if (code === nationwideCityCode) return "全国";
  for (const prov of cityTreeOptions) {
    if (prov.value === code) return prov.label;
    const city = prov.children?.find((item) => item.value === code);
    if (city) return city.label;
  }
  return "已选城市";
}

export function getCitiesLabel(
  cities: number[] | null | undefined,
  fallbackCity?: number | null,
): string {
  const effective =
    cities && cities.length > 0
      ? cities
      : fallbackCity && fallbackCity > 0
        ? [fallbackCity]
        : [];
  if (effective.length === 0 || (effective.length === 1 && effective[0] === nationwideCityCode)) {
    return "全国";
  }
  const labels = Array.from(new Set(effective.map((code) => getCityLabel(code))));
  if (labels.length <= 3) return labels.join(" · ");
  return `${labels.slice(0, 2).join(" · ")} · 共 ${labels.length} 城`;
}
