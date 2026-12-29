import assert from "node:assert/strict";
import test from "node:test";
import { batteryMonthly, daysUntil, lastOfMonth, monthKeys } from "./ownership-insights.ts";

test("calendar countdown validates dates and handles leap years", () => {
  assert.equal(daysUntil("2028-02-29", "2028-02-28"), 1);
  assert.equal(daysUntil("2028-02-28", "2028-03-01"), -2);
  assert.equal(daysUntil("2027-02-29", "2027-02-01"), null);
  assert.equal(daysUntil("2027-01-1", "2027-02-01"), null);
});
test("rolling calendar months cross the year boundary", () => {
  assert.deepEqual(monthKeys("2027-02-01", 3), ["2026-12", "2027-01", "2027-02"]);
  assert.equal(monthKeys("2026-12-29").length, 12);
  assert.equal(lastOfMonth("2028-02"), "2028-02-29");
  assert.deepEqual(monthKeys("invalid"), []);
});
test("battery medians exclude invalid and duplicate dates, indicate swaps, and require samples", () => {
  const rows = batteryMonthly([
    { day: "2026-11-01", fullRangeKm: 450 }, { day: "2026-11-02", fullRangeKm: 460 },
    { day: "2026-12-01", fullRangeKm: 440 }, { day: "2026-12-02", fullRangeKm: 450 },
    { day: "2026-12-02", fullRangeKm: 450 }, { day: "2026-12-03", fullRangeKm: 470 },
    { day: "2026-12-04", fullRangeKm: 0 }, { day: "2026-12-05", fullRangeKm: NaN },
    { day: "2026-12-06", fullRangeKm: null }, { day: "2026-12-30", fullRangeKm: 999 },
  ], ["2026-12-03"], "2026-12-29");
  assert.deepEqual(rows.at(-2), { month: "2026-11", samples: 2, median: null, swaps: 0 });
  assert.deepEqual(rows.at(-1), { month: "2026-12", samples: 3, median: 450, swaps: 1 });
  assert.equal(rows[0].median, null);
});
