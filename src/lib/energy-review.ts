type Park = { state: string; moved: boolean; startAt: number; endAt: number | null;
  startSoc: number | null; endSoc: number | null; guardMs?: number; guardLoss?: number };
type Charge = { kind: string; startAt: number; endAt: number | null; energyKwh: number | null;
  cost: number | null; currency: string };

export function parkingReview(rows: Park[]) {
  let hours = 0, loss = 0, count = 0, guardHours = 0, guardLoss = 0;
  for (const r of rows) {
    if (r.state !== "parked" || r.moved || !r.endAt || r.endAt <= r.startAt) continue;
    if (r.guardMs && r.guardMs > 0 && r.guardLoss != null && Number.isFinite(r.guardLoss)) {
      guardHours += r.guardMs / 3600000;
      guardLoss += r.guardLoss;
    }
    if (r.startSoc == null || r.endSoc == null || !(r.startSoc <= 100 && r.endSoc >= 0 && r.startSoc >= r.endSoc)) continue;
    count++;
    hours += (r.endAt - r.startAt) / 3600000;
    loss += r.startSoc - r.endSoc;
  }
  return { hours, loss, count, guardHours, guardLoss, daily: hours >= 12 ? loss * 24 / hours : null };
}

export function chargeReview(rows: Charge[]) {
  let cost = 0, priced = 0, missing = 0, energy = 0, hours = 0, pairedCost = 0, pairedEnergy = 0;
  for (const r of rows) {
    if (r.kind !== "charge" || !r.endAt || r.endAt <= r.startAt) continue;
    const paid = r.currency === "CNY" && r.cost != null && Number.isFinite(r.cost) && r.cost >= 0;
    if (paid) { cost += r.cost!; priced++; } else missing++;
    if (!r.energyKwh || r.energyKwh <= 0 || !Number.isFinite(r.energyKwh)) continue;
    energy += r.energyKwh;
    hours += (r.endAt - r.startAt) / 3600000;
    if (paid) { pairedEnergy += r.energyKwh; pairedCost += r.cost!; }
  }
  return { cost: priced ? cost : null, missing, averageKw: hours ? energy / hours : null,
    unitPrice: pairedEnergy ? pairedCost / pairedEnergy : null };
}

export function efficiency(stored: number | null, metered: number) {
  return stored != null && stored > 0 && Number.isFinite(metered) && metered >= stored ? stored / metered * 100 : null;
}
