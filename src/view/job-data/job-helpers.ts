import type { OfferPackage } from "@/types/job-detail";

export const PRESET_JOB_TAGS = [
  "梦中情司",
  "内推",
  "重点跟进",
  "已加微信",
  "远程优先",
] as const;

export type AnalysisReportTab = "overview" | "skills" | "questions" | "prep";

export function hasOfferPackage(pkg?: OfferPackage | null): boolean {
  if (!pkg) return false;
  if (
    typeof pkg.base_monthly_k === "number" &&
    Number.isFinite(pkg.base_monthly_k) &&
    pkg.base_monthly_k > 0
  ) {
    return true;
  }
  if (
    typeof pkg.months === "number" &&
    Number.isFinite(pkg.months) &&
    pkg.months > 0
  ) {
    return true;
  }
  return Boolean(
    pkg.bonus_note?.trim() ||
      pkg.equity_note?.trim() ||
      pkg.sign_on_note?.trim() ||
      pkg.commute_note?.trim() ||
      pkg.deadline?.trim(),
  );
}
