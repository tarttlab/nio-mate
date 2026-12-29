import { localFetch } from "./local-api";

export interface OwnershipPlan {
  budgetCents: number | null;
  serviceDue: string | null;
  insuranceDue: string | null;
  inspectionDue: string | null;
  expenseDue: string | null;
  remindDays: number;
  notify: boolean;
  autoBackup: boolean;
  telegramQueries: boolean;
  telegramStatusEnabled: boolean;
  telegramStatusIntervalHours: number;
}

async function requestPlan(key: string, patch?: Partial<OwnershipPlan>): Promise<OwnershipPlan> {
  const res = await localFetch("/api/ownership-plan", {
    method: patch ? "PUT" : "GET",
    headers: { "X-Vehicle": key, "Content-Type": "application/json" },
    ...(patch ? { body: JSON.stringify(patch) } : {}),
  });
  const body = await res.json().catch(() => ({})) as { ok?: boolean; plan?: OwnershipPlan; error?: string };
  if (!res.ok || !body.ok || !body.plan) throw new Error(body.error ?? "无法读取或保存用车计划");
  return { ...body.plan, telegramQueries: body.plan.telegramQueries ?? false, telegramStatusEnabled: body.plan.telegramStatusEnabled ?? false,
    telegramStatusIntervalHours: body.plan.telegramStatusIntervalHours ?? 24 };
}

export const readPlan = (key: string) => requestPlan(key);
export const savePlan = (key: string, patch: Partial<OwnershipPlan>) => requestPlan(key, patch);
