import { useState } from "react";
import { costReview } from "../lib/cost";
import { budgetSnapshot, parseBudget } from "../lib/statistics-insights";
import { periodTotal, type VehicleStatistics } from "../lib/statistics";

const money = (value: number) => `¥${value.toLocaleString("zh-CN", { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;

/** 预算试算仅留在当前界面，不写配置、也不上传。 */
export function MonthlyBudget({ stats, today, cars }: { stats: VehicleStatistics; today: string; cars: number }) {
  const [input, setInput] = useState("");
  const month = today.slice(0, 7);
  const review = costReview(stats, { first: `${month}-01`, last: today }, today);
  const parking = periodTotal(stats, month).parkingCost;
  const budget = parseBudget(input);
  const { recorded, balance, missing } = budgetSnapshot(review, parking, budget);

  return <section className="stat-chart cost-review">
    <h2>本月用车预算</h2>
    <p className="stat-note">{month} · {cars > 1 ? `合计 ${cars} 辆车` : "当前车辆"} · 截至 {today}</p>
    <p className="cost-total"><strong>{recorded === null ? "—" : money(recorded)}</strong>
      <span className="stat-note">本月已知支出</span></p>
    <form className="journey-form" onSubmit={event => event.preventDefault()}>
      <label>预算（元）<input type="text" inputMode="decimal" value={input} placeholder="例如 2000"
        aria-invalid={input.trim() !== "" && budget === null} onChange={event => setInput(event.target.value)} /></label>
      {input.trim() !== "" && budget === null && <p className="problem wide" role="alert">请输入大于 0、最多两位小数且不超过 1000 万元的金额。</p>}
    </form>
    {balance !== null && budget !== null && recorded !== null && <dl aria-live="polite">
      <div><dt>{balance < 0 ? "已知支出超预算" : "按已知支出剩余"}</dt><dd>{money(Math.abs(balance))}</dd></div>
      <div><dt>预算使用比例</dt><dd>{(recorded / budget * 100).toLocaleString("zh-CN", { maximumFractionDigits: 1 })}%</dd></div>
    </dl>}
    {recorded === null && <p className="stat-note">暂无已知费用，暂不能计算预算余额。</p>}
    {missing > 0 && <p className="stat-note">另有 {missing} 次补能或维保没有费用记录，实际余额可能更少。</p>}
    <p className="stat-note">包含已录补能、维保、按天分摊的固定支出及估算停车费；未记录支出不在内。预算仅本次页面试算，不保存。</p>
  </section>;
}
