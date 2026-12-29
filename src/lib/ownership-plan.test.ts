import assert from "node:assert/strict";
import test from "node:test";
import { readPlan, savePlan } from "./ownership-plan.ts";

const plan = {
  budgetCents: null, serviceDue: null, insuranceDue: null, inspectionDue: null, expenseDue: null,
  remindDays: 30, notify: false, autoBackup: false,
  telegramStatusEnabled: false, telegramStatusIntervalHours: 24,
};

test("Telegram report settings use the existing vehicle-scoped plan API", async () => {
  const original = globalThis.fetch;
  const requests: Array<{ path: string; method?: string; vehicle: string | null; body?: string }> = [];
  globalThis.fetch = async (input, init) => {
    requests.push({ path: String(input), method: init?.method, vehicle: new Headers(init?.headers).get("X-Vehicle"),
      body: typeof init?.body === "string" ? init.body : undefined });
    const patch = typeof init?.body === "string" ? JSON.parse(init.body) : {};
    return Response.json({ ok: true, plan: { ...plan, ...patch } });
  };
  try {
    assert.equal((await readPlan("car-a")).telegramStatusEnabled, false);
    const saved = await savePlan("car-b", { telegramStatusEnabled: true, telegramStatusIntervalHours: 6 });
    assert.equal(saved.telegramStatusEnabled, true);
    assert.equal(saved.telegramStatusIntervalHours, 6);
    assert.deepEqual(requests, [
      { path: "/api/ownership-plan", method: "GET", vehicle: "car-a", body: undefined },
      { path: "/api/ownership-plan", method: "PUT", vehicle: "car-b", body: '{"telegramStatusEnabled":true,"telegramStatusIntervalHours":6}' },
    ]);
  } finally { globalThis.fetch = original; }
});

test("older plan responses default to notifications off; rejected saves report failure", async () => {
  const original = globalThis.fetch;
  globalThis.fetch = async () => {
    const { telegramStatusEnabled: _enabled, telegramStatusIntervalHours: _hours, ...legacy } = plan;
    return Response.json({ ok: true, plan: legacy });
  };
  try {
    const legacy = await readPlan("car-a");
    assert.equal(legacy.telegramStatusEnabled, false);
    assert.equal(legacy.telegramQueries, false);
    assert.equal(legacy.telegramStatusIntervalHours, 24);
    globalThis.fetch = async () => Response.json({ ok: false, error: "周期无效" }, { status: 400 });
    await assert.rejects(() => savePlan("car-a", { telegramStatusIntervalHours: 2 }), /周期无效/);
  } finally { globalThis.fetch = original; }
});
