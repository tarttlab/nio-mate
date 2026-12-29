import { useEffect, useState } from "react";
import { costReview } from "../lib/cost";
import { budgetSnapshot, parseBudget } from "../lib/statistics-insights";
import { daysUntil, lastOfMonth, monthKeys } from "../lib/ownership-insights";
import { readPlan, savePlan, type OwnershipPlan } from "../lib/ownership-plan";
import { periodTotal, type VehicleStatistics } from "../lib/statistics";

const money = (value: number) => `¥${value.toLocaleString("zh-CN", { minimumFractionDigits: 2, maximumFractionDigits: 2 })}`;
const dates = [
  ["serviceDue", "维保"], ["insuranceDue", "保险"], ["inspectionDue", "年检"], ["expenseDue", "费用"],
] as const;

export function MonthlyBudget({ stats, today, cars, vehicleKey }: { stats: VehicleStatistics; today: string; cars: number; vehicleKey?: string }) {
  const [input, setInput] = useState("");
  const [plan, setPlan] = useState<OwnershipPlan | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [message, setMessage] = useState("");
  useEffect(() => {
    if (!vehicleKey) return;
    let active = true;
    readPlan(vehicleKey).then(value => {
      if (!active) return;
      setPlan(value);
      setInput(value.budgetCents === null ? "" : (value.budgetCents / 100).toFixed(2));
    }, err => { if (active) setError(String(err.message ?? err)); });
    return () => { active = false; };
  }, [vehicleKey]);

  const month = today.slice(0, 7);
  const review = costReview(stats, { first: `${month}-01`, last: today }, today);
  const parking = periodTotal(stats, month).parkingCost;
  const budget = parseBudget(input);
  const { recorded, balance, missing } = budgetSnapshot(review, parking, budget);
  const invalid = input.trim() !== "" && budget === null;

  async function submit() {
    if (!vehicleKey || !plan || invalid || busy) return;
    setBusy(true); setError(""); setMessage("");
    try {
      const saved = await savePlan(vehicleKey, { ...plan, budgetCents: budget === null ? null : Math.round(budget * 100) });
      setPlan(saved); setMessage("已保存当前车辆的用车计划");
    } catch (err) { setError(err instanceof Error ? err.message : "保存失败"); }
    finally { setBusy(false); }
  }

  return <section className="stat-chart cost-review ownership-plan">
    <h2>本月用车预算</h2>
    <p className="stat-note">{month} · {cars > 1 ? `合计 ${cars} 辆车` : "当前车辆"} · 截至 {today}</p>
    <p className="cost-total"><strong>{recorded === null ? "—" : money(recorded)}</strong><span className="stat-note">本月已知支出</span></p>
    {balance !== null && <dl aria-live="polite"><div>
      <dt>{balance < 0 ? "已知支出超预算" : "按已知支出剩余"}</dt><dd>{money(Math.abs(balance))}</dd>
    </div></dl>}
    {missing > 0 && <p className="stat-note">{missing} 笔费用未知，未计入合计；实际支出可能更高。</p>}
    <form className="ownership-form" onSubmit={event => { event.preventDefault(); void submit(); }}>
      <label>月预算（元）<input type="text" inputMode="decimal" value={input} placeholder="例如 2000"
        disabled={busy || (!!vehicleKey && !plan && !error)}
        aria-invalid={invalid} onChange={event => { setInput(event.target.value); setMessage(""); }} /></label>
      {invalid && <p className="problem" role="alert">请输入大于 0、最多两位小数且不超过 1000 万元的金额。</p>}
      {plan ? <>
        <h3>用车到期计划</h3>
        <p className="stat-note">按车主填写的日期提醒，不自动推断保险或法定年检日期。</p>
        <div className="ownership-dates">{dates.map(([field, label]) => {
          const left = plan[field] ? daysUntil(plan[field]!, today) : null;
          return <label key={field}>{label}<input type="date" value={plan[field] ?? ""} disabled={busy}
            onChange={event => { setPlan({ ...plan, [field]: event.target.value || null }); setMessage(""); }} />
            <small className={left !== null && left <= 0 ? "problem" : "stat-note"}>
              {left === null ? "未设置" : left < 0 ? `已逾期 ${-left} 天` : left === 0 ? "今天到期" : `剩余 ${left} 天`}
            </small></label>;
        })}</div>
        <label>提前提醒（天）<input type="number" min="1" max="90" required value={plan.remindDays} disabled={busy}
          onChange={event => { setPlan({ ...plan, remindDays: Number(event.target.value) }); setMessage(""); }} /></label>
        <label className="ownership-check"><input type="checkbox" checked={plan.notify} disabled={busy}
          onChange={event => { setPlan({ ...plan, notify: event.target.checked }); setMessage(""); }} />启用到期推送（沿用通知渠道及免打扰设置）</label>
        <label className="ownership-check"><input type="checkbox" checked={plan.autoBackup} disabled={busy}
          onChange={event => { setPlan({ ...plan, autoBackup: event.target.checked }); setMessage(""); }} />每日数据库自动备份（保留 7 个轮换槽）</label>
        <h3>Telegram 只读查询</h3>
        <label className="ownership-check"><input type="checkbox" checked={plan.telegramQueries} disabled={busy}
          onChange={event => { setPlan({ ...plan, telegramQueries: event.target.checked }); setMessage(""); }} />允许已配置的私人聊天查询当前车辆</label>
        <p className="stat-note">仅当前选中车辆响应。请使用专用 Bot 和本人数字 Chat ID，不能与其他接收消息的程序共用。发送 /help 查看指令。</p>
        <h3>Telegram 定时车况</h3>
        <label className="ownership-check"><input type="checkbox" checked={plan.telegramStatusEnabled} disabled={busy}
          onChange={event => { setPlan({ ...plan, telegramStatusEnabled: event.target.checked }); setMessage(""); }} />自动发送当前车辆状态</label>
        {plan.telegramStatusEnabled && <label>发送周期
          <select value={plan.telegramStatusIntervalHours} disabled={busy}
            onChange={event => { setPlan({ ...plan, telegramStatusIntervalHours: Number(event.target.value) }); setMessage(""); }}>
            {[1, 3, 6, 12, 24].map(hours => <option key={hours} value={hours}>{hours === 24 ? "每 24 小时（每天一次）" : `每 ${hours} 小时`}</option>)}
          </select>
        </label>}
        <p className="stat-note">使用通知设置中的 Telegram Bot；遵循免打扰。首次启用后在下一轮检查发送，之后按周期推送缓存车况，不主动唤醒车辆，不发送精确位置、原始车辆 ID 或凭据。</p>
        <button className="btn" type="submit" disabled={busy || invalid}>{busy ? "保存中…" : "保存用车计划"}</button>
      </> : <p className="stat-note">{vehicleKey && !error ? "正在读取用车计划…" : "当前只能试算预算；请选择支持用车计划的单辆车。"}</p>}
      {error && <p className="problem" role="alert">{error}</p>}
      {message && <p className="stat-note" role="status">{message}</p>}
    </form>
  </section>;
}

export function LongTermCosts({ stats, today }: { stats: VehicleStatistics; today: string }) {
  const rows = monthKeys(today).map(month => {
    const end = lastOfMonth(month);
    const period = { first: month + "-01", last: end < today ? end : today };
    const review = costReview(stats, period, today);
    const monthStats = periodTotal(stats, month);
    return { month, ...budgetSnapshot(review, monthStats.parkingCost, null), km: monthStats.driveDistanceKm };
  });
  const known = rows.filter(row => row.recorded !== null);
  const total = known.reduce((sum, row) => sum + row.recorded!, 0);
  const km = rows.reduce((sum, row) => sum + row.km, 0);
  const missing = rows.reduce((sum, row) => sum + row.missing, 0);
  return <section className="stat-chart">
    <h2>近 12 个月用车成本</h2>
    <dl className="stat-tiles plain">
      <div><dt>已知支出（含估算停车）</dt><dd>{known.length ? money(total) : "—"}</dd></div>
      <div><dt>记录里程</dt><dd>{km.toLocaleString("zh-CN", {maximumFractionDigits: 1})} km</dd></div>
      <div><dt>未知费用笔数</dt><dd>{missing}</dd></div>
    </dl>
    <div className="insights-table"><table><thead><tr><th>月份</th><th>已知支出</th><th>费用缺失</th><th>里程 km</th></tr></thead>
      <tbody>{rows.map(row => <tr key={row.month}><td>{row.month}</td><td>{row.recorded === null ? "—" : money(row.recorded)}</td>
        <td>{row.missing}</td><td>{row.km.toLocaleString("zh-CN", {maximumFractionDigits: 1})}</td></tr>)}</tbody>
    </table></div>
    <p className="stat-note">固定支出按天分摊；包含已录入的补能、维保、保险等费用及估算停车。未记录不等于零，未计入折旧等未登记费用。</p>
  </section>;
}
