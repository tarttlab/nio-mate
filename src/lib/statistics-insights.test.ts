import assert from "node:assert/strict";
import test from "node:test";
import { budgetSnapshot, parseBudget, statisticsCsv } from "./statistics-insights";
import type { EnergyBill, PeriodStatistics } from "./statistics";

const bucket = (month: string): PeriodStatistics["buckets"][number] => ({
  month, label: "ignored", swapCount: 1, swapCost: 23.45, chargeCount: 2, chargeCost: 12.34,
  chargeEnergyKwh: 20.125, parkingCost: 35, fixedCost: 44.44, driveCount: 3,
  driveDistanceKm: 100.123, driveMinutes: 100, driveEnergyKwh: 20, longestDriveKm: 50,
  odometerStartKm: null, odometerEndKm: null,
});
const bill = (day: string, cost: number | null): EnergyBill => ({ day, cost, kind: "charge", place: "隐私地点" });

test("budget validates finite positive amounts in yuan", () => {
  assert.equal(parseBudget(" 2000.50 "), 2000.5);
  for (const value of ["", "0", "-1", "2e3", "NaN", "Infinity", "0.001", "10000001", "1,000"]) assert.equal(parseBudget(value), null);
});

test("budget distinguishes unknown cost, known zero and over-budget balance", () => {
  const unknown = { total: null, missing: 2, missingService: 1 };
  assert.deepEqual(budgetSnapshot(unknown, 0, 100), { recorded: null, balance: null, missing: 3 });
  assert.deepEqual(budgetSnapshot({ ...unknown, total: 0 }, 0, 100), { recorded: 0, balance: 100, missing: 3 });
  assert.deepEqual(budgetSnapshot({ ...unknown, total: 80.02 }, 20.01, 100), { recorded: 100.03, balance: -0.03, missing: 3 });
  assert.equal(budgetSnapshot(unknown, 10, null).recorded, 10);
});

test("monthly CSV includes exact dates, amount precision, missing counts and no private place", () => {
  const csv = statisticsCsv([bucket("2026-01"), bucket("2026-02")], [bill("2026-01-01", null), bill("2026-01-02", 0), bill("2026-02-02", null)], false);
  assert.ok(csv.startsWith("\ufeff月份,"));
  assert.ok(csv.includes("2026-01,1,23.45,2,12.34,20.125,35,44.44,1,3,100.123\r\n"));
  assert.ok(csv.includes("2026-02,1,23.45,2,12.34,20.125,35,44.44,1"));
  assert.ok(!csv.includes("隐私地点") && !csv.includes("ignored"));
});

test("daily CSV excludes monthly parking and counts missing costs for the day only", () => {
  const csv = statisticsCsv([bucket("2026-01-02")], [bill("2026-01-01", null), bill("2026-01-02", null)], true);
  assert.ok(csv.startsWith("\ufeff日期,"));
  assert.ok(!csv.includes("停车费"));
  assert.ok(csv.includes("2026-01-02,1,23.45,2,12.34,20.125,44.44,1,3,100.123"));
});

test("yearly CSV groups missing costs by year, not month", () => {
  const csv = statisticsCsv([bucket("2026")], [bill("2026-01-01", null), bill("2026-12-01", null), bill("2025-12-01", null)], false);
  assert.ok(csv.startsWith("\ufeff年份,"));
  assert.ok(csv.includes("2026,1,23.45,2,12.34,20.125,35,44.44,2,3,100.123"));
});
