const DAY = 86_400_000;

function dateValue(day: string): number | null {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(day)) return null;
  const ms = Date.parse(day + "T00:00:00Z");
  return Number.isFinite(ms) && new Date(ms).toISOString().slice(0, 10) === day ? ms : null;
}

export function daysUntil(day: string, today: string): number | null {
  const end = dateValue(day), start = dateValue(today);
  return start === null || end === null ? null : (end - start) / DAY;
}

export function monthKeys(today: string, count = 12): string[] {
  const ms = dateValue(today);
  if (ms === null || !Number.isInteger(count) || count < 1 || count > 120) return [];
  const month = new Date(ms);
  month.setUTCDate(1);
  return Array.from({ length: count }, (_, i) => {
    const date = new Date(month);
    date.setUTCMonth(date.getUTCMonth() - count + 1 + i);
    return date.toISOString().slice(0, 7);
  });
}

export function lastOfMonth(month: string): string {
  const date = new Date(month + "-01T00:00:00Z");
  date.setUTCMonth(date.getUTCMonth() + 1, 0);
  return date.toISOString().slice(0, 10);
}

export function batteryMonthly(days: { day: string; fullRangeKm: number | null }[], swaps: string[], today: string) {
  const distinct = new Map(days.filter(row => dateValue(row.day) !== null && row.day <= today &&
    row.fullRangeKm !== null && Number.isFinite(row.fullRangeKm) && row.fullRangeKm > 0).map(row => [row.day, row.fullRangeKm!]));
  return monthKeys(today).map(month => {
    const samples = [...distinct].filter(([day]) => day.startsWith(month)).map(([, value]) => value).sort((a, b) => a - b);
    const mid = Math.floor(samples.length / 2);
    const median = samples.length < 3 ? null : samples.length % 2 ? samples[mid] : (samples[mid - 1] + samples[mid]) / 2;
    return { month, samples: samples.length, median, swaps: swaps.filter(day => dateValue(day) !== null && day <= today && day.startsWith(month)).length };
  });
}
