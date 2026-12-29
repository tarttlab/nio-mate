//! Opt-in periodic Telegram reports. Read scoped cached files only, never wake or command the car.
use crate::persist::current_timestamp;
use crate::push::Channel;
use crate::vehicle_alerts::DispatchOptions;
use nio_api::AppState;
use nio_auth::NioCar;
use nio_core::{local_day_key, DAY_MS, SHANGHAI_OFFSET_MS};
use nio_store::Store;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const TAG: &str = "telegram_status";
const DOCUMENT: &str = "telegram_status_delivery";
const HOUR_MS: i64 = 3_600_000;
const RETRY_MS: i64 = 30 * 60_000;
const STALE_MS: i64 = 2 * HOUR_MS;

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
struct Delivery {
    last_attempt: Option<i64>,
    last_sent: Option<i64>,
}

impl Delivery {
    fn due(&self, now: i64, hours: u32) -> bool {
        let elapsed = |at: Option<i64>, wait| {
            at.is_none_or(|at| now.saturating_sub(at) >= wait)
        };
        elapsed(self.last_attempt, RETRY_MS)
            && elapsed(self.last_sent, i64::from(hours) * HOUR_MS)
    }
}

fn read_json(path: &Path) -> Value {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|n| n.is_finite())
}

fn reading(value: &Value, min: f64, max: f64, unit: &str, decimals: usize) -> String {
    number(value)
        .filter(|n| (min..=max).contains(n))
        .map(|n| format!("{n:.decimals$}{unit}"))
        .unwrap_or_else(|| "未知".into())
}

/// Battery sample timestamp: never substitute "now" for missing data.
fn sample_time(value: &Value, now: i64) -> Option<i64> {
    let n = number(value)?;
    if n < 1_000_000_000.0 {
        return None;
    }
    let ms = if n < 1e11 { n * 1000.0 } else { n } as i64;
    (ms <= now.saturating_add(5 * 60_000)).then_some(ms)
}

fn time_text(at: i64) -> String {
    let minute = (at + SHANGHAI_OFFSET_MS).rem_euclid(DAY_MS) / 60_000;
    format!("{} {:02}:{:02}（北京时间）", local_day_key(at, SHANGHAI_OFFSET_MS),
        minute / 60, minute % 60)
}

/// Allowlist fields explicitly: raw payloads, locations, IDs and error strings never enter messages.
fn report(vehicle_id: &str, vehicle: &Value, fetch: &Value, now: i64) -> String {
    if !nio_fetch::matches_vehicle(vehicle, vehicle_id, false) {
        return "暂无当前车辆的可用车况，请检查车辆同步。".into();
    }
    let Some(state) = crate::mqtt::state_payload("", vehicle, fetch, &[], now) else {
        return "暂无当前车辆的可用车况，请检查车辆同步。".into();
    };
    let status = &vehicle["data"]["status"];
    let soc = &status["soc_status"];
    let age = sample_time(&soc["sample_time"], now);
    let mut lines = vec!["最近缓存车况（非实时）".to_string()];
    match age {
        Some(at) => {
            lines.push(format!("电量采样：{}", time_text(at)));
            if now.saturating_sub(at) > STALE_MS {
                lines.push("⚠️ 电量采样已超过 2 小时，其他读数也可能滞后。".into());
            }
        }
        None => lines.push("⚠️ 电量采样时间未知，无法确认车况时效。".into()),
    }
    match fetch["ok"].as_bool() {
        Some(true) => {
            if let Some(at) = sample_time(&fetch["at"], now) {
                lines.push(format!("最近本地同步：{}", time_text(at)));
            }
        }
        Some(false) => lines.push("⚠️ 最近一次同步未成功。以下为缓存记录。".into()),
        None => {}
    }
    let driving = match state["state"].as_str() {
        Some("driving") => "行驶中",
        Some("charging") => "充电中",
        Some("parked") if !state["vehicle_state"].is_null() => "停放",
        Some("swap") => "换电中",
        _ => "未知",
    };
    let locked = match state["locked"].as_bool() {
        Some(true) => "已上锁",
        Some(false) => "未上锁",
        None => "未知",
    };
    lines.extend([
        format!("电量：{}", reading(&soc["soc"], 0.0, 100.0, "%", 1)),
        format!("标准续航：{}", reading(&soc["remaining_range"], 0.0, 3000.0, " km", 0)),
        format!("实际续航：{}", reading(&soc["remaining_actual_range"], 0.0, 3000.0, " km", 0)),
        format!("状态：{driving}"),
        format!("车锁：{locked}"),
        format!("累计里程：{}", reading(&status["exterior_status"]["mileage"], 0.0, 10_000_000.0, " km", 1)),
        format!("车内温度：{}", reading(&status["hvac_status"]["temperature"], -80.0, 100.0, " °C", 1)),
        format!("车外温度：{}", reading(&status["hvac_status"]["outside_temperature"], -80.0, 100.0, " °C", 1)),
    ]);
    if driving == "充电中" {
        lines.push(format!("充电功率：{}", reading(&soc["charging_power"], 0.0, 1_000_000.0, " W", 0)));
    }
    lines.join("\n")
}

fn prepare(db: &Path, profile: &str, vehicle: &str, now: i64) -> Option<(Delivery, String)> {
    let store = Store::open_data_dir(db).ok()?;
    let plan = store.ownership_plan(profile, vehicle).ok()?;
    if !plan.telegram_status_enabled {
        return None;
    }
    let saved = store.read_document(profile, vehicle, DOCUMENT).ok()?;
    let mut delivery: Delivery = match saved {
        Some(saved) => serde_json::from_value(saved).ok()?,
        None => Delivery::default(),
    };
    if !delivery.due(now, plan.telegram_status_interval_hours) {
        return None;
    }
    let dir = crate::vehicle_extra::resolve_extra_data_dir(db, profile, Some(vehicle));
    let body = report(vehicle, &read_json(&dir.join("vehicle.json")),
        &read_json(&dir.join("last-fetch.json")), now);
    // Reserve an attempt before sending: on failures, restart or uncertain delivery, do not
    // flood the chat every tick. Only a successful Telegram response advances the full interval.
    delivery.last_attempt = Some(now);
    let record = serde_json::to_value(&delivery).ok()?;
    store.write_document(profile, vehicle, DOCUMENT, Some(&record), now).ok()?;
    Some((delivery, body))
}

fn still_active(state: &AppState, profile: &str, car: &NioCar) -> bool {
    let core = state.core.lock().unwrap();
    core.session.has_active_account()
        && core.session.account().is_some_and(|account| {
            account.login.profile == profile && account.login.cars.iter().any(|owned| owned.id == car.id)
        })
}

pub(crate) async fn tick(
    db: &Path,
    profile: &str,
    car: &NioCar,
    options: &DispatchOptions,
    state: &AppState,
    cancel: &AtomicBool,
) {
    let now = current_timestamp();
    if cancel.load(Ordering::Relaxed) || !options.rules.wants(TAG)
        || options.rules.quiet_ms(now) > 0 || !still_active(state, profile, car)
    {
        return;
    }
    let Some(channel) = options.push.iter().find(|channel| matches!(channel, Channel::Telegram { .. })) else {
        return;
    };
    let (path, owner, vehicle) = (db.to_path_buf(), profile.to_string(), car.id.clone());
    let Ok(Some((mut delivery, body))) =
        tokio::task::spawn_blocking(move || prepare(&path, &owner, &vehicle, now)).await
    else {
        return;
    };
    if cancel.load(Ordering::Relaxed) || !still_active(state, profile, car)
        || options.rules.quiet_ms(current_timestamp()) > 0
    {
        return;
    }
    // Only the configured display name (not raw IDs), formatted as a single line.
    let name: String = car.name.chars().filter(|c| !c.is_control()).take(60).collect();
    let name = if name.trim().is_empty() || (!car.id.is_empty() && name.contains(car.id.as_str())) {
        "当前车辆"
    } else {
        name.trim()
    };
    let title = format!("NIO Mate · {name} · 定时车况");
    if channel.send(&title, &body, TAG, now).await.is_err() {
        eprintln!("[nio-mated] Telegram 车况推送失败，将按退避周期重试");
        return;
    }
    let sent = current_timestamp();
    delivery.last_sent = Some(sent);
    let (path, owner, vehicle) = (db.to_path_buf(), profile.to_string(), car.id.clone());
    let saved = tokio::task::spawn_blocking(move || {
        let store = Store::open_data_dir(&path).ok()?;
        let record = serde_json::to_value(&delivery).ok()?;
        store.write_document(&owner, &vehicle, DOCUMENT, Some(&record), sent).ok()
    }).await;
    if !matches!(saved, Ok(Some(()))) {
        eprintln!("[nio-mated] Telegram 车况已发送，但保存发送记录失败");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_800_000_000_000;

    #[test]
    fn intervals_reserve_attempts_and_prevent_catchup_bursts() {
        let mut delivery = Delivery::default();
        assert!(delivery.due(NOW, 24));
        delivery.last_attempt = Some(NOW);
        assert!(!delivery.due(NOW + RETRY_MS - 1, 24));
        assert!(delivery.due(NOW + RETRY_MS, 24));
        delivery.last_sent = Some(NOW);
        assert!(!delivery.due(NOW + DAY_MS - 1, 24));
        assert!(delivery.due(NOW + DAY_MS, 24));
        assert!(delivery.due(NOW + 3 * DAY_MS, 24));
        assert!(!delivery.due(NOW - 1, 1));
    }

    fn fixture(sample: Value) -> Value {
        json!({"data":{"vehicle_id":"v1","status":{
            "soc_status":{"soc":75,"remaining_range":420,"remaining_actual_range":350,"sample_time":sample},
            "door_status":{"vehicle_lock_status":1},"exterior_status":{"vehicle_state":2,"mileage":12000},
            "position_status":{"latitude":31.123456,"longitude":121.123456},
            "hvac_status":{"temperature":21,"outside_temperature":5},
            "vin":"PRIVATE-VIN-123","token":"PRIVATE-TOKEN"
        }}})
    }

    #[test]
    fn report_marks_stale_missing_and_failed_sync_without_leaking_raw_fields() {
        let text = report("v1", &fixture(json!((NOW - 3 * HOUR_MS) / 1000)),
            &json!({"ok":false,"error":"PRIVATE-ERROR"}), NOW);
        for expected in ["75.0%", "420 km", "350 km", "已上锁", "超过 2 小时", "同步未成功"] {
            assert!(text.contains(expected), "{expected}");
        }
        for private in ["31.123456", "121.123456", "PRIVATE-VIN", "PRIVATE-TOKEN", "PRIVATE-ERROR", "v1"] {
            assert!(!text.contains(private), "{private}");
        }
        assert!(report("v1", &fixture(Value::Null), &Value::Null, NOW).contains("采样时间未知"));
        assert!(report("other", &fixture(json!(NOW)), &Value::Null, NOW).contains("暂无当前车辆"));
        assert!(report("v1", &Value::Null, &Value::Null, NOW).contains("暂无当前车辆"));
    }

    #[test]
    fn request_preparation_is_opt_in_scoped_and_persistent() {
        let root = std::env::temp_dir().join(format!("nio-telegram-{}", nio_auth::random_uuid()));
        let db = root.join("data");
        let store = Store::open_data_dir(&db).unwrap();
        assert!(prepare(&db, "p1", "v1", NOW).is_none());
        store.patch_ownership_plan("p1", "v1", &json!({
            "telegramStatusEnabled":true,"telegramStatusIntervalHours":3
        }), NOW).unwrap();
        let dir = crate::vehicle_extra::resolve_extra_data_dir(&db, "p1", Some("v1"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("vehicle.json"), fixture(json!(NOW)).to_string()).unwrap();
        let (_, message) = prepare(&db, "p1", "v1", NOW).unwrap();
        assert!(message.contains("75.0%"));
        assert!(prepare(&db, "p1", "v1", NOW + 60_000).is_none());
        assert!(prepare(&db, "p2", "v1", NOW).is_none());
        assert!(prepare(&db, "p1", "v2", NOW).is_none());
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalid_numbers_and_future_samples_are_unknown() {
        assert_eq!(reading(&Value::Null, 0.0, 100.0, "%", 1), "未知");
        assert_eq!(reading(&json!(-1), 0.0, 100.0, "%", 1), "未知");
        assert_eq!(reading(&json!("75.5"), 0.0, 100.0, "%", 1), "75.5%");
        assert_eq!(sample_time(&json!(NOW + HOUR_MS), NOW), None);
        assert_eq!(sample_time(&json!(NOW / 1000), NOW), Some(NOW));
    }
}

const HELP: &str = "/status 车况 · /battery 电量 · /charge 充电 · /guard 守卫 · /lock 车锁 · /mileage 里程 · /cost 本月补能费用 · /health 最近同步";

fn command<'a>(message: &'a Value, owner: i64, since: i64, now: i64) -> Option<&'a str> {
    let date = message["date"].as_i64()?;
    if owner <= 0 || message["chat"]["type"] != "private"
        || message["chat"]["id"].as_i64() != Some(owner)
        || message["from"]["id"].as_i64() != Some(owner)
        || message["from"]["is_bot"] != false
        || message.get("forward_origin").is_some()
        || date < since || date < now - 90 || date > now + 5
    { return None; }
    match message["text"].as_str()?.trim() {
        cmd @ ("/help" | "/start" | "/status" | "/battery" | "/charge" | "/guard" |
            "/lock" | "/mileage" | "/cost" | "/health") => Some(cmd),
        _ => None,
    }
}

fn answer(db: &Path, profile: &str, id: &str, cmd: &str, now: i64) -> Option<String> {
    let store = Store::open_data_dir(db).ok()?;
    if !store.ownership_plan(profile, id).ok()?.telegram_queries { return None; }
    if matches!(cmd, "/help" | "/start") { return Some(HELP.to_string()); }
    if cmd == "/cost" {
        let stats = store.vehicle_statistics(profile, id, now).ok()?;
        let day = local_day_key(now, SHANGHAI_OFFSET_MS);
        let bills: Vec<_> = stats.bills.iter().filter(|b| b.day.starts_with(&day[..7])).collect();
        let prices: Vec<_> = bills.iter().filter_map(|b| b.cost).collect();
        let total = if prices.is_empty() { "未知".into() } else { format!("¥{:.2}", prices.iter().sum::<f64>()) };
        return Some(format!("本月已知充换电费用 {total}，缺少金额 {} 笔", bills.len() - prices.len()));
    }
    let dir = crate::vehicle_extra::resolve_extra_data_dir(db, profile, Some(id));
    let fetch = read_json(&dir.join("last-fetch.json"));
    if cmd == "/health" {
        let at = sample_time(&fetch["at"], now).map(time_text).unwrap_or_else(|| "时间未知".into());
        let result = match fetch["ok"].as_bool() { Some(true) => "成功", Some(false) => "失败", _ => "未知" };
        return Some(format!("最近同步：{result} · {at}"));
    }
    let data = read_json(&dir.join("vehicle.json"));
    if !nio_fetch::matches_vehicle(&data, id, false) { return None; }
    if cmd == "/status" { return Some(report(id, &data, &fetch, now)); }
    let s = &data["data"]["status"];
    let soc = &s["soc_status"];
    let value = match cmd {
        "/battery" => format!("电量 {} · 实际续航 {}", reading(&soc["soc"],0.0,100.0,"%",1),
            reading(&soc["remaining_actual_range"],0.0,3000.0," km",0)),
        "/charge" => match number(&soc["charge_state"]) {
            Some(1.0) => format!("充电中 · {}", reading(&soc["charging_power"],0.0,1e6," W",0)),
            Some(0.0) => "未充电".into(), Some(2.0) => "充电完成".into(),
            Some(3.0) => "充电故障".into(), _ => "充电状态未知".into(),
        },
        "/guard" => match number(&s["offcar_mode_status"]["defender_mode"]) {
            Some(v) if v >= 2.0 && v.fract() == 0.0 => "守卫已开启",
            Some(0.0 | 1.0) => "守卫已退出", _ => "守卫状态未知",
        }.to_string(),
        "/lock" => match number(&s["door_status"]["vehicle_lock_status"]) {
            Some(1.0) => "已上锁", Some(0.0) => "未上锁", _ => "车锁状态未知",
        }.to_string(),
        "/mileage" => format!("累计里程 {}", reading(&s["exterior_status"]["mileage"],0.0,1e7," km",1)),
        _ => return None,
    };
    let at = sample_time(&soc["sample_time"], now).map(time_text).unwrap_or_else(|| "未知".into());
    Some(format!("缓存记录 · {value}\n电量采样时间：{at}\n请以车辆实际状态为准"))
}

fn selected(state: &AppState) -> Option<(String, String)> {
    let core = state.core.lock().ok()?;
    if !core.session.has_active_account() { return None; }
    let login = &core.session.account()?.login;
    let id = login.vehicle_id.clone()?;
    login.cars.iter().any(|c| c.id == id).then(|| (login.profile.clone(), id))
}

fn bot(config: &crate::DaemonConfig, profile: &str) -> Option<Channel> {
    let env = crate::change::job_env(&crate::fetch::env_file_path(config, profile));
    crate::push::channels(|key| env.get(key).cloned()).into_iter()
        .find(|c| matches!(c, Channel::Telegram { .. }))
}

/// A dedicated bot only. Never remove webhooks or process commands queued before activation.
pub(crate) async fn queries(config: crate::DaemonConfig, state: std::sync::Arc<AppState>,
    cancel: std::sync::Arc<AtomicBool>) {
    let Ok(client) = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(25)).build() else { return };
    let db = config.data_dir.join("data");
    let mut previous = None;
    let mut offset = 0_i64;
    let mut since = 0_i64;
    while !cancel.load(Ordering::Relaxed) {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        let Some(scope) = selected(&state) else { previous = None; continue };
        let Some(channel) = bot(&config, &scope.0) else { previous = None; continue };
        let Channel::Telegram { origin, token, chat } = &channel else { continue };
        let Ok(owner) = chat.parse::<i64>() else { continue };
        if owner <= 0 || origin.trim_end_matches('/') != "https://api.telegram.org"
            || !token.contains(':') || !token.bytes().all(|b| b.is_ascii_alphanumeric() || b":-_".contains(&b))
        { continue; }
        let path = db.clone();
        let (p, v) = scope.clone();
        let enabled = tokio::task::spawn_blocking(move || {
            Store::open_data_dir(&path).and_then(|s| s.ownership_plan(&p, &v))
                .is_ok_and(|plan| plan.telegram_queries)
        }).await.unwrap_or(false);
        if !enabled {
            previous = None;
            tokio::time::sleep(std::time::Duration::from_secs(25)).await;
            continue;
        }
        let identity = (scope.clone(), channel.clone());
        if previous.as_ref() != Some(&identity) {
            previous = Some(identity);
            since = current_timestamp() / 1000 + 1;
            offset = 0;
        }
        let url = format!("https://api.telegram.org/bot{token}/getUpdates");
        let response = client.post(url).json(&serde_json::json!({
            "offset":offset,"timeout":15,"limit":30,"allowed_updates":["message"]
        })).send().await;
        let Ok(res) = response else { continue };
        if !res.status().is_success() {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            continue;
        }
        let Ok(body) = res.json::<Value>().await else { continue };
        let Some(updates) = body["result"].as_array() else { continue };
        for update in updates {
            let Some(seq) = update["update_id"].as_i64() else { continue };
            if seq < offset { continue; }
            offset = seq.saturating_add(1);
            let now = current_timestamp();
            let Some(cmd) = command(&update["message"], owner, since, now / 1000) else { continue };
            let (p, v) = scope.clone();
            let path = db.clone();
            let cmd = cmd.to_string();
            let Ok(Some(reply)) = tokio::task::spawn_blocking(move || answer(&path, &p, &v, &cmd, now)).await else { continue };
            if cancel.load(Ordering::Relaxed) || selected(&state).as_ref() != Some(&scope)
                || bot(&config, &scope.0).as_ref() != Some(&channel) { break; }
            let _ = channel.send("NIO Mate · 当前车辆", &reply, "query", now).await;
        }
    }
}

#[cfg(test)]
mod query_tests {
    use super::*;
    #[test]
    fn private_owner_only_and_no_control_commands() {
        let mut msg = serde_json::json!({"date":100,"chat":{"type":"private","id":7},
            "from":{"id":7,"is_bot":false},"text":"/guard"});
        assert_eq!(command(&msg, 7, 80, 110), Some("/guard"));
        assert_eq!(command(&msg, 8, 80, 110), None);
        assert_eq!(command(&msg, 7, 101, 110), None);
        msg["text"] = Value::from("/unlock");
        assert_eq!(command(&msg, 7, 80, 110), None);
        msg["text"] = Value::from("/lock");
        msg["chat"]["type"] = Value::from("group");
        assert_eq!(command(&msg, 7, 80, 110), None);
    }
}
