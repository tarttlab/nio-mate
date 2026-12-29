import { toCsv } from "../../apps/web/modules/core.js";
import type { CostReview } from "./cost";
import type { EnergyBill, PeriodStatistics } from "./statistics";

/** 预算金额只接受人民币元（最多两位小数）；留空、不合法或超出范围时不做试算。 */
export function parseBudget(value: string): number | null {
  const trimmed = value.trim();
  if (!/^\d+(?:\.\d{1,2})?$/.test(trimmed)) return null;
  const amount = Number(trimmed);
  return Number.isFinite(amount) && amount > 0 && amount <= 10_000_000 ? amount : null;
}

const cents = (value: number) => Math.round((value + Number.EPSILON) * 100);

/** 月内按天分摊的费用之外，停车费只有月汇总。没有已知费用时不把未知当作零。 */
export function budgetSnapshot(review: Pick<CostReview, "total" | "missing" | "missingService">, parkingCost: number, budget: number | null) {
  const recorded = review.total === null && parkingCost === 0 ? null : cents((review.total ?? 0) + parkingCost) / 100;
  const balance = recorded === null || budget === null ? null : (cents(budget) - cents(recorded)) / 100;
  return { recorded, balance, missing: review.missing + review.missingService };
}

/** CSV 只含汇总数字和日历时间，不含车名、位置、VIN、订单号或登录信息。 */
export function statisticsCsv(buckets: PeriodStatistics["buckets"], bills: EnergyBill[], daily: boolean): string {
  const missing = new Map<string, number>();
  // 每种粒度都使用与统计桶一致的完整日期前缀（而非只含月份的界面标签）。
  const length = daily ? 10 : buckets[0]?.month.length ?? 7;
  for (const bill of bills) {
    if (bill.cost !== null) continue;
    const key = bill.day.slice(0, length);
    missing.set(key, (missing.get(key) ?? 0) + 1);
  }
  const rows = buckets.map(row => [
    row.month, row.swapCount, cents(row.swapCost) / 100, row.chargeCount,
    cents(row.chargeCost) / 100, Math.round(row.chargeEnergyKwh * 1000) / 1000,
    ...(daily ? [] : [cents(row.parkingCost) / 100]),
    cents(row.fixedCost) / 100, missing.get(row.month) ?? 0,
    row.driveCount, Math.round(row.driveDistanceKm * 1000) / 1000,
  ]);
  return toCsv([[
    daily ? "日期" : length === 4 ? "年份" : "月份", "换电次数", "已知换电费用（元）", "充电次数",
    "已知充电费用（元）", "充电电量（kWh）",
    ...(daily ? [] : ["估算停车费（元）"]), "已录固定支出（元）", "补能费用未记录次数",
    "行程次数", "行程里程（km）",
  ], ...rows]);
}
