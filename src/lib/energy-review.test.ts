import assert from "node:assert/strict";
import test from "node:test";
import { parkingReview, chargeReview, efficiency } from "./energy-review.ts";

test("parking excludes movement, incomplete stays and rising SOC", () => {
  const p = { state:"parked", moved:false, startAt:0, endAt:43200000, startSoc:80, endSoc:77, guardMs:3600000, guardLoss:0.5 };
  const result = parkingReview([p, {...p,moved:true}, {...p,endAt:null}, {...p,state:"driving"},
    {...p,endSoc:88,guardMs:0}]);
  assert.deepEqual(result, { hours:12, count:1, loss:3, daily:6, guardHours:1, guardLoss:0.5 });
  assert.equal(parkingReview([{...p,endAt:3600000}]).daily, null);
});
test("charge costs distinguish zero and unknown and use only paired measurements", () => {
  const row = { kind:"charge", startAt:0, endAt:3600000, energyKwh:20, cost:10, currency:"CNY" };
  const result = chargeReview([row,{...row,cost:null},{...row,cost:0},{...row,energyKwh:null},
    {...row,kind:"swap"},{...row,endAt:null}]);
  assert.deepEqual(result,{cost:20,missing:1,averageKw:20,unitPrice:0.25});
  assert.equal(chargeReview([{...row,currency:"USD"}]).cost,null);
});
test("efficiency rejects absent and inconsistent inputs", () => {
  assert.equal(efficiency(18,20),90);
  assert.equal(efficiency(null,20),null);
  assert.equal(efficiency(20,18),null);
  assert.equal(efficiency(0,0),null);
});
