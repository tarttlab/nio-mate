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
