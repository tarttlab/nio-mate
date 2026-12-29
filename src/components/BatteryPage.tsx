import { useState } from "react";
import { chargeReview, efficiency, parkingReview } from "../lib/energy-review";
import { speedBands, type TripEnergies } from "../../apps/web/modules/core.js";
import { batteryChange, chargeHabits, dwellAdvice, getJson, rangeAt, realRange, type BatteryHistory } from "../lib/battery";
import { mapCoordsFromGcj02 } from "../lib/gcj02";
import { reachablePlaces, type PlaceHistory } from "../lib/places";
import { fetchVehicleData } from "../lib/storage";
import type { DriveRecord, EnergySessionRecord, VehicleStateRecord } from "../lib/timeline";
import { batteryMonthly } from "../lib/ownership-insights";
import { shanghaiToday } from "../lib/usage";
import { extractVehicleStatus, isValidGps } from "../lib/vehicle";
import { Bars, HourChart, LineChart, useLoaded } from "./SimpleCharts";

const RECENT = 90 * 86_400_000;
const SHOWN_PLACES = 8;
const number = (value: number, digits = 0) => value.toLocaleString("zh-CN", { maximumFractionDigits: digits });
const km = (value: number) => `${number(value)} km`;
const percent = (value: number | null) => value === null ? "—" : `${number(value)}%`;

async function load() {
  const [battery, drives, sessions, vehicle, settings, places, energy, parking] = await Promise.all([
    getJson<BatteryHistory>("/api/battery", "battery"),
    getJson<DriveRecord[]>("/api/drives?limit=100000", "drives"),
    getJson<EnergySessionRecord[]>("/api/energy-sessions?limit=500&offset=0", "sessions"),
    fetchVehicleData(),
    getJson<{ lfpBattery: boolean }>("/api/car-settings", "settings"),
    getJson<PlaceHistory>("/api/places", "history"),
    // 连接的服务器版本较旧时没有
    getJson<TripEnergies>("/api/trip-energy", "energy").catch(() => null),
    getJson<VehicleStateRecord[]>("/api/vehicle-states", "states").catch(() => null),
  ]);
  return { parking, battery, drives, sessions, speeds: speedBands(energy?.trips ?? []), lfp: settings.lfpBattery, places, status: vehicle && extractVehicleStatus(vehicle) };
}

export function BatteryPage({ stamp }: { stamp: unknown }) {
  const { data, error } = useLoaded(load, stamp);
  if (error) return <p className="problem" role="alert">{error}</p>;
  if (!data) return <p className="muted" role="status">正在读取…</p>;
  const { battery, drives, sessions, places, status, speeds } = data;
  const range = realRange(drives.filter(drive => drive.startAt >= Date.now() - RECENT));
  const soc = status?.soc_status?.soc;
  const temperature = status?.hvac_status?.outside_temperature;
  const reported = status?.soc_status?.remaining_range;
  const full = range && rangeAt(range, temperature);
  // 行程还不够推算时，用车辆自己显示的实际续航
  const shown = status?.soc_status?.remaining_actual_range;
  const fullKm = full || (soc && shown ? shown / soc * 100 : null);
  const position = status?.position_status;
  const reach = soc != null && fullKm && position && isValidGps(position.latitude, position.longitude)
    ? reachablePlaces(places, mapCoordsFromGcj02(position.latitude, position.longitude), soc, fullKm).slice(0, SHOWN_PLACES) : [];
  const swaps = sessions.filter(row => row.kind === "swap").map(row => shanghaiToday(row.startAt));
  const days = battery.days.filter(row => row.fullRangeKm !== null);
  const change = batteryChange(battery.days, swaps);
  const habits = chargeHabits(sessions);
  const dwell = battery.dwellMinutes.reduce((sum, minutes) => sum + minutes, 0);

  return <div className="statistics">
    <section className="stat-chart">
      <h2>真实续航</h2>
      {range && full ? <>
        <dl className="stat-tiles plain">
          <div><dt>满电可行驶</dt><dd>{km(full)}</dd><dd className="stat-note">按近 90 天 {range.samples} 次行程{temperature != null ? `、当前 ${number(temperature)} °C ` : " "}推算</dd></div>
          {soc != null && <div><dt>当前 {number(soc)}% 可行驶</dt><dd>{km(full * soc / 100)}</dd>
            {reported != null && reported > 0 && <dd className="stat-note">车辆显示 {km(reported)}，达成率 {number(full * soc / reported)}%</dd>}</div>}
        </dl>
        {range.temperatures.length > 1 && <><h3>不同气温下的满电续航</h3>
          <Bars rows={range.temperatures.map(row => ({
            label: `${row.from} ~ ${row.from + 5} °C`, value: `${km(row.full)} · ${row.samples} 次`,
            share: row.full / Math.max(...range.temperatures.map(other => other.full)),
          }))} /></>}
      </> : <p className="empty-state">至少需要 3 次超过 10 km 的行程才能推算。继续开车后会自动出现。</p>}
    </section>
    <div className="stat-charts">
      <EnergyReview parking={data.parking} sessions={sessions} />
      {reach.length > 0 && <section className="stat-chart">
        <h2>到常去地点</h2>
        <p className="stat-note">从现在的位置出发，按{full ? "近 90 天行程推算的真实续航" : "车辆显示的实际续航"}（满电 {km(fullKm!)}）估算。</p>
        <ol className="route-list">{reach.map(({ place, km: distance, measured, oneWay, roundTrip }) => <li key={`${place.lat},${place.lng}`}>
          <span>{place.name ?? place.address ?? "未命名地点"}</span>
          <small>{measured ? "" : "约 "}{km(distance)}{measured ? "" : "（按直线估算）"} · {oneWay < 0 ? "电量不够到达" : `单程剩 ${Math.round(oneWay)}% · 往返${roundTrip < 0 ? "电量不够" : `剩 ${Math.round(roundTrip)}%`}`}</small></li>)}</ol>
      </section>}
      <section className="stat-chart">
        <h2>标准续航变化</h2>
        {change ? <p className="battery-change"><strong>{km(change.last)}</strong><span className="stat-note">
          最近一周的满电标准续航；{change.since} 时为 {km(change.first)}，{Math.abs(change.last / change.first - 1) < 0.005 ? "基本没有变化"
            : `${change.last > change.first ? "增加" : "减少"} ${number(Math.abs(change.last / change.first - 1) * 100, 1)}%`}</span></p>
          : <p className="stat-note">{swaps.length ? "换电后电池不同，只比较最近一次换电之后的数据；" : ""}满 14 天记录后显示变化。</p>}
        {days.length > 1 && <LineChart title="满电标准续航" format={km} marks={swaps} markLabel="换电"
          points={days.map(row => ({ label: row.day, value: row.fullRangeKm! }))} />}
      </section>
      <section className="stat-chart">
        <h2>近 12 个月电池趋势</h2>
        <p className="stat-note">满电标准续航的月度中位数，至少 3 天有效记录；换电会改变电池，不能将此趋势视为 SOH（电池健康度）。换电次数以已同步记录为准。</p>
        <div className="insights-table"><table><thead><tr><th>月份</th><th>续航中位数</th><th>样本天数</th><th>换电次数</th></tr></thead>
          <tbody>{batteryMonthly(battery.days, swaps, shanghaiToday()).map(row => <tr key={row.month}><td>{row.month}</td><td>{row.median === null ? "—" : km(row.median)}</td><td>{row.samples}</td><td>{row.swaps}</td></tr>)}</tbody>
        </table></div>
      </section>
      {speeds.length > 1 && <section className="stat-chart">
        <h2>车速和电耗</h2>
        <p className="stat-note">近 90 天，每百公里几度。</p>
        <Bars rows={speeds.map(row => ({
          label: row.to === null ? `${row.from} 以上` : `${row.from}–${row.to}`, value: `${number(row.per100, 1)} 度 · ${km(row.km)}`,
          share: row.per100 / Math.max(...speeds.map(other => other.per100)),
        }))} />
        <p className="stat-note">单位 km/h，按约 1 公里一小段的平均速度分档，数据来自蔚来的行程记录。低速含等红灯和堵车时空调等的耗电。</p>
      </section>}
      <section className="stat-chart">
        <h2>电量停留</h2>
        {dwell >= 24 * 60 ? <>
          <Bars rows={battery.dwellMinutes.map((minutes, i) => ({
            label: `${i * 10}–${i * 10 + 10}%`, value: `${number(minutes / dwell * 100)}%`, share: minutes / Math.max(...battery.dwellMinutes),
          })).reverse()} />
          <p className="stat-note">{dwellAdvice(battery.dwellMinutes, data.lfp)}</p>
        </> : <p className="empty-state">记录满一天后显示。</p>}
      </section>
      <section className="stat-chart">
        <h2>充电习惯</h2>
        {habits.count ? <>
          <dl className="stat-tiles plain">
            <div><dt>充电</dt><dd>{habits.count} 次</dd><dd className="stat-note">约 {number(habits.energyKwh, 1)} kWh · 快充 {habits.fast} · 慢充 {habits.slow}</dd></div>
            <div><dt>平均起止电量</dt><dd>{percent(habits.averageStart)} → {percent(habits.averageEnd)}</dd></div>
            <div><dt>平均电价</dt><dd>{habits.pricePerKwh === null ? "—" : `¥${habits.pricePerKwh.toFixed(2)}`}</dd><dd className="stat-note">每度，只算有费用的充电</dd></div>
          </dl>
          <h3>开始充电的时间</h3><HourChart hours={habits.hours} label="开始充电的时间" />
        </> : <p className="empty-state">还没有充电记录。换电记录在统计总览中。</p>}
      </section>
    </div>
  </div>;
}

function EnergyReview({ parking, sessions }: { parking: VehicleStateRecord[] | null; sessions: EnergySessionRecord[] }) {
  const p = parkingReview(parking ?? []);
  const c = chargeReview(sessions);
  const [entry, setEntry] = useState("");
  const [meter, setMeter] = useState("");
  const rows = sessions.filter(r => r.kind === "charge" && r.endAt && r.endAt > r.startAt && (r.energyKwh ?? 0) > 0);
  const row = rows.find(r => r.id === entry);
  const rate = efficiency(row?.energyKwh ?? null, Number(meter));
  return <>
    <section className="stat-chart">
      <h2>停车与守卫耗电</h2>
      {parking === null ? <p role="alert">停车记录读取失败</p> : <>
        <p>{p.count ? `已结束的停车共 ${p.count} 次，${p.hours.toFixed(1)} 小时，累计下降 ${p.loss.toFixed(1)} 个百分点` : "暂无有效停车样本"}</p>
        <p>{p.daily === null ? "累计满 12 小时后显示日均损耗" : `折合每天下降 ${p.daily.toFixed(2)} 个百分点`}</p>
        <p>{p.guardHours ? `守卫开启期间共 ${p.guardHours.toFixed(1)} 小时，净下降 ${p.guardLoss.toFixed(1)} 个百分点` : "暂无连续守卫样本"}</p>
        <p className="stat-note">排除已检测到移动的停车记录。守卫仅统计相邻采样间隔不超过一小时、里程相同且两端均开启的区间，包含同期其他用电。</p>
      </>}
    </section>
    <section className="stat-chart ownership-form">
      <h2>充电成本与效率</h2>
      <p>已知费用 {c.cost == null ? "—" : "¥" + c.cost.toFixed(2)} · 缺少人民币费用 {c.missing} 笔</p>
      <p>均价 {c.unitPrice == null ? "—" : "¥" + c.unitPrice.toFixed(2) + "/kWh"} · 平均功率 {c.averageKw == null ? "—" : c.averageKw.toFixed(2) + " kW"}</p>
      <p className="stat-note">取已载入的最多 500 条补能记录中已结束的充电。均价只统计费用和电量齐全的记录。</p>
      {rows.length > 0 && <>
        <label>选择充电记录<select value={entry} onChange={e => { setEntry(e.target.value); setMeter(""); }}>
          <option value="">请选择</option>{rows.map(r => <option key={r.id} value={r.id}>{new Date(r.startAt).toLocaleString("zh-CN")} · {r.energyKwh!.toFixed(2)} kWh</option>)}
        </select></label>
        {row && <label>同次充电桩计量（kWh）<input type="number" min="0" step="any" value={meter} onChange={e => setMeter(e.target.value)} /></label>}
        {row && meter && <p role="status">{rate == null ? "请核对输入，桩端电量应不小于估算入电量" : `估算效率 ${rate.toFixed(1)}%`}</p>}
        <p className="stat-note">估算入电量除以桩端计量。电量采样和容量估算会产生误差，桩端输入仅本页试算。</p>
      </>}
    </section>
  </>;
}
