//! Observed transitions from the successful vehicle poll, not commands or a periodic status report.
use crate::alert_rules::AlertRules;
use crate::vehicle_alerts::VehicleAlert;
use nio_core::{local_day_key, DAY_MS, SHANGHAI_OFFSET_MS};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::sync::Mutex;

const FILE: &str = "vehicle-events.json";
static STATE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
struct Observation {
    active: bool,
    /// Vehicle-reported sample timestamp, when provided.
    sampled_at: Option<i64>,
    /// Local poll time, to prevent older overlapping polls from overwriting a newer baseline.
    observed_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(default)]
struct Events {
    driving: Option<Observation>,
    charging: Option<Observation>,
    defending: Option<Observation>,
    guard_counter: Option<(Observation, u32)>,
    fault: Option<Observation>,
    windows: [Option<Observation>; 5],
    locked: Option<Observation>,
    parked: Option<Observation>,
    warned_windows: [bool; 5],
    fault_sent: bool,
    drain: Option<(i64, f64, f64)>,
    drain_sent: bool,
}

fn read_number(block: &Value, key: &str) -> Option<f64> {
    block[key].as_f64().or_else(|| block[key].as_str()?.parse().ok()).filter(|v| v.is_finite())
}

fn reading(block: &Value, key: &str, now: i64, classify: impl FnOnce(f64) -> Option<bool>) -> Option<Observation> {
    let active = classify(read_number(block, key)?)?;
    let sampled_at = read_number(block, "sample_time")
        .filter(|v| *v >= 1_000_000_000.0)
        .map(|v| (if v < 1e11 { v * 1000.0 } else { v }) as i64);
    // A future sample is not reliable enough to establish a transition.
    if sampled_at.is_some_and(|at| at > now.saturating_add(5 * 60_000)) {
        return None;
    }
    Some(Observation { active, sampled_at, observed_at: now })
}

/// Baseline on the first known value. Missing/unknown readings never reset a baseline.
/// Known stale or duplicate source timestamps cannot create a transition.
fn update(slot: &mut Option<Observation>, current: Option<Observation>) -> Option<bool> {
    let mut current = current?;
    let Some(old) = *slot else {
        *slot = Some(current);
        return None;
    };
    if current.observed_at < old.observed_at
        || matches!((old.sampled_at, current.sampled_at), (Some(a), Some(b)) if b <= a)
    {
        return None;
    }
    // Keep a source-time watermark even when the next successful poll omits sample_time.
    current.sampled_at = current.sampled_at.or(old.sampled_at);
    *slot = Some(current);
    (old.active != current.active).then_some(current.active)
}

const WINDOWS: [(&str, &str); 5] = [
    ("win_front_left_posn", "左前窗"),
    ("win_front_right_posn", "右前窗"),
    ("win_rear_left_posn", "左后窗"),
    ("win_rear_right_posn", "右后窗"),
    ("sun_roof_posn", "天窗"),
];

fn details(status: &Value, now: i64) -> String {
    let minute = (now + SHANGHAI_OFFSET_MS).rem_euclid(DAY_MS) / 60_000;
    let mut text = format!("检测时间：{} {:02}:{:02}（北京时间）",
        local_day_key(now, SHANGHAI_OFFSET_MS), minute / 60, minute % 60);
    let soc = &status["soc_status"];
    if let Some(value) = read_number(soc, "soc").filter(|v| (0.0..=100.0).contains(v)) {
        text.push_str(&format!("\n电量：{value:.1}%"));
    }
    if let Some(value) = read_number(soc, "remaining_actual_range").filter(|v| (0.0..=3000.0).contains(v)) {
        text.push_str(&format!("\n实际续航：{value:.0} km"));
    }
    text
}

impl Events {
    fn guard_increase(&mut self, status: &Value, now: i64) -> Option<u32> {
        let block = &status["offcar_mode_status"];
        let count = read_number(block, "defender_mode_warn_count")?;
        if !(0.0..=f64::from(u32::MAX)).contains(&count) || count.fract() != 0.0 {
            return None;
        }
        let count = count as u32;
        let current = reading(block, "defender_mode", now, |v| {
            (v >= 0.0 && v.fract() == 0.0).then_some(v >= 2.0)
        })?;
        if self.defending.is_some_and(|last| last.observed_at > now
            || matches!((last.sampled_at, current.sampled_at), (Some(a), Some(b)) if b < a))
        {
            return None;
        }
        let old = self.guard_counter;
        let mut stamp = old.map(|(stamp, _)| stamp);
        let previous = stamp;
        update(&mut stamp, Some(current));
        if stamp == previous {
            return None;
        }
        self.guard_counter = Some((stamp?, count));
        let (last, before) = old?;
        (last.active && current.active && count > before).then(|| count - before)
    }

    // One baseline per stationary session. Never bridge an unknown, moving or charging sample.
    fn drain_loss(&mut self, status: &Value, now: i64) -> Option<f64> {
        let soc = &status["soc_status"];
        let ext = &status["exterior_status"];
        let previous = self.drain.take();
        let point = (|| {
            if !matches!(read_number(ext, "vehicle_state"), Some(2.0 | 3.0))
                || !matches!(read_number(soc, "charge_state"), Some(0.0 | 2.0)) {
                return None;
            }
            let at = reading(soc, "soc", now, |_| Some(true))?.sampled_at?;
            if now - at > 30 * 60_000 { return None; }
            let level = read_number(soc, "soc").filter(|v| (0.0..=100.0).contains(v))?;
            let km = read_number(ext, "mileage").filter(|v| *v >= 0.0)?;
            Some((at, level, km))
        })();
        let Some((at, level, km)) = point else {
            if matches!(read_number(ext, "vehicle_state"), Some(1.0 | 4.0))
                || read_number(soc, "charge_state") == Some(1.0) { self.drain_sent = false; }
            return None;
        };
        self.drain = point;
        let (start, initial, mileage) = previous?;
        if at <= start { self.drain = previous; return None; }
        if km != mileage || level > initial {
            self.drain_sent = false;
            return None;
        }
        if at - start > 6 * 3_600_000 { return None; }
        self.drain = previous;
        let loss = initial - level;
        (at - start >= 30 * 60_000 && loss >= 5.0 && !self.drain_sent).then_some(loss)
    }

    fn safety(&mut self, status: &Value, now: i64, rules: &AlertRules) -> Vec<VehicleAlert> {
        let mut alerts = Vec::new();
        let quiet = rules.quiet_ms(now) > 0;
        if let Some(loss) = self.drain_loss(status, now) {
            if !quiet && rules.wants("parking_drain") {
                self.drain_sent = true;
                alerts.push(VehicleAlert {
                    key: "parking_drain", title: "停车电量下降较快",
                    body: format!("停车采样区间内下降 {loss:.1} 个百分点，请核实用电情况。\n{}", details(status, now)),
                    cooldown_ms: None,
                });
            }
        }
        let increase = self.guard_increase(status, now);
        if let Some(delta) = increase.filter(|_| !quiet && rules.wants("guard_warning")) {
            alerts.push(VehicleAlert {
                key: "guard_warning", title: "守卫模式新增告警",
                body: format!("新增 {delta} 次告警，请在蔚来 App 核实。\n{}", details(status, now)),
                cooldown_ms: None,
            });
        }

        let fault = reading(&status["soc_status"], "charge_state", now, |v| match v {
            3.0 => Some(true),
            0.0 | 1.0 | 2.0 => Some(false),
            _ => None,
        });
        update(&mut self.fault, fault);
        if self.fault.is_some_and(|f| !f.active) {
            self.fault_sent = false;
        } else if !quiet && rules.wants("charge_fault") && !self.fault_sent
            && fault.is_some_and(|f| f.active) && self.fault.is_some_and(|f| f.active)
        {
            self.fault_sent = true;
            alerts.push(VehicleAlert {
                key: "charge_fault", title: "车辆上报充电故障",
                body: details(status, now), cooldown_ms: None,
            });
        }

        let locked = reading(&status["door_status"], "vehicle_lock_status", now, |v| match v {
            1.0 => Some(true), 0.0 => Some(false), _ => None,
        });
        let parked = reading(&status["exterior_status"], "vehicle_state", now, |v| match v {
            2.0 | 3.0 => Some(true), 1.0 | 4.0 => Some(false), _ => None,
        });
        update(&mut self.locked, locked);
        update(&mut self.parked, parked);
        if self.locked.is_some_and(|v| !v.active) || self.parked.is_some_and(|v| !v.active) {
            self.warned_windows.fill(false);
        }
        let armed = [locked, parked, self.locked, self.parked].iter()
            .all(|v| v.is_some_and(|sample| sample.active));
        let mut open = Vec::new();
        for (i, (key, name)) in WINDOWS.iter().enumerate() {
            let window = reading(&status["window_status"], key, now, |v| {
                (0.0..=100.0).contains(&v).then_some(v > 0.0)
            });
            update(&mut self.windows[i], window);
            if self.windows[i].is_some_and(|v| !v.active) {
                self.warned_windows[i] = false;
            } else if armed && !quiet && rules.wants("window_open") && !self.warned_windows[i]
                && window.is_some_and(|v| v.active) && self.windows[i].is_some_and(|v| v.active)
            {
                self.warned_windows[i] = true;
                open.push(*name);
            }
        }
        if !open.is_empty() {
            alerts.push(VehicleAlert {
                key: "window_open", title: "车辆已锁，车窗未关",
                body: format!("请检查{}。\n{}", open.join("、"), details(status, now)),
                cooldown_ms: None,
            });
        }
        alerts
    }

    fn observe(&mut self, status: &Value, now: i64, rules: &AlertRules) -> Vec<VehicleAlert> {
        // Same explicit meanings as the dashboard (vehicle.ts and DashboardCards.tsx).
        // 0 for vehicle_state is unknown, not proof of parking.
        let driving = reading(&status["exterior_status"], "vehicle_state", now, |value| match value {
            1.0 => Some(true),
            2.0 | 3.0 | 4.0 => Some(false),
            _ => None,
        });
        let charging = reading(&status["soc_status"], "charge_state", now, |value| match value {
            1.0 => Some(true),
            0.0 | 2.0 | 3.0 => Some(false),
            _ => None,
        });
        // Upstream dashboard treats defender_mode >= 2 as enabled. Never use UI default
        // values or infer this from lock state or driving state.
        let defending = reading(&status["offcar_mode_status"], "defender_mode", now, |value| {
            (value >= 0.0 && value.fract() == 0.0).then_some(value >= 2.0)
        });
        let started = update(&mut self.driving, driving) == Some(true);
        let charging_started = update(&mut self.charging, charging) == Some(true);
        let guard = update(&mut self.defending, defending);
        if guard.is_some() {
            self.guard_counter = None;
        }
        let safety = self.safety(status, now, rules);

        // Always advance the baseline, even in quiet hours or when a type is turned off.
        // Do not replay an old transient event when sending is enabled again.
        if rules.quiet_ms(now) > 0 {
            return Vec::new();
        }
        let started = started && rules.wants("vehicle_started");
        let guard_off = guard == Some(false) && rules.wants("guard_off");
        let detail = details(status, now);
        let mut alerts = Vec::new();
        let make = |key, title, body: String| VehicleAlert { key, title, body, cooldown_ms: None };
        if started && guard_off {
            alerts.push(make("vehicle_started", "车辆已开始行驶 · 守卫模式已退出", detail.clone()));
        } else if started {
            alerts.push(make("vehicle_started", "车辆已开始行驶", detail.clone()));
        } else if guard_off {
            alerts.push(make("guard_off", "守卫模式已退出", detail.clone()));
        }
        if guard == Some(true) && rules.wants("guard_on") {
            alerts.push(make("guard_on", "守卫模式已开启", detail.clone()));
        }
        if charging_started && rules.wants("charge_start") {
            alerts.push(make("charge_start", "车辆已开始充电", detail));
        }
        alerts.extend(safety);
        alerts
    }
}

/// Persist the event baseline before emitting anything, so restart or repeated samples
/// do not replay a transition. The directory is already scoped to the account and car.
pub(crate) fn evaluate(data_dir: &Path, status: &Value, now: i64, rules: &AlertRules) -> Vec<VehicleAlert> {
    let _guard = STATE_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    let file = data_dir.join(FILE);
    let previous: Events = std::fs::read(&file).ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    let mut next = previous.clone();
    let due = next.observe(status, now, rules);
    if next != previous {
        let Ok(bytes) = serde_json::to_vec(&next) else { return Vec::new() };
        if nio_auth::write_private_atomic(&file, &bytes).is_err() {
            eprintln!("[vehicle-events] 保存状态失败，暂不推送以防重复");
            return Vec::new();
        }
    }
    due
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_800_000_000_000;
    fn status(driving: i64, charging: i64, guarding: i64) -> Value {
        json!({"exterior_status":{"vehicle_state":driving},
            "soc_status":{"charge_state":charging,"soc":75,"remaining_actual_range":300},
            "offcar_mode_status":{"defender_mode":guarding}})
    }
    fn keys(alerts: &[VehicleAlert]) -> Vec<&'static str> {
        alerts.iter().map(|a| a.key).collect()
    }

    #[test]
    fn baselines_combined_start_guard_transitions_and_charge_cycles() {
        let mut state = Events::default();
        let rules = AlertRules::default();
        assert!(state.observe(&status(2,0,2), NOW, &rules).is_empty());
        let first = state.observe(&status(1,0,1), NOW + 1, &rules);
        assert_eq!(keys(&first), ["vehicle_started"]);
        assert!(first[0].title.contains("守卫模式已退出"));
        assert!(state.observe(&status(1,0,1), NOW + 2, &rules).is_empty());
        assert_eq!(keys(&state.observe(&status(2,0,2), NOW + 3, &rules)), ["guard_on"]);
        assert_eq!(keys(&state.observe(&status(3,1,2), NOW + 4, &rules)), ["charge_start"]);
        assert!(state.observe(&status(3,1,2), NOW + 5, &rules).is_empty());
        assert!(state.observe(&status(2,2,2), NOW + 6, &rules).is_empty());
        assert_eq!(keys(&state.observe(&status(3,1,2), NOW + 7, &rules)), ["charge_start"]);
        assert_eq!(keys(&state.observe(&status(2,0,1), NOW + 8, &rules)), ["guard_off"]);
    }

    #[test]
    fn missing_and_out_of_order_values_do_not_create_false_events() {
        let mut state = Events::default();
        let rules = AlertRules::default();
        let mut guarded = status(2, 0, 2);
        guarded["offcar_mode_status"]["sample_time"] = json!(NOW / 1000);
        state.observe(&guarded, NOW, &rules);
        assert!(state.observe(&json!({}), NOW + 1, &rules).is_empty());
        assert!(state.observe(&status(0,99,-1), NOW + 2, &rules).is_empty());
        let mut older = status(2, 0, 0);
        older["offcar_mode_status"]["sample_time"] = json!(NOW / 1000 - 10);
        assert!(state.observe(&older, NOW + 3, &rules).is_empty());
        let mut fresh = status(2, 0, 1);
        fresh["offcar_mode_status"]["sample_time"] = json!(NOW / 1000 + 1);
        assert_eq!(keys(&state.observe(&fresh, NOW + 1000, &rules)), ["guard_off"]);
        assert!(state.observe(&guarded, NOW + 1001, &rules).is_empty());
    }

    #[test]
    fn disabled_transitions_are_not_replayed() {
        let mut state = Events::default();
        let off = AlertRules::from_lookup(|key| (key == "NIO_ALERT_OFF")
            .then(|| "guard_off,charge_start,vehicle_started".to_string()));
        state.observe(&status(2,0,2), NOW, &off);
        assert!(state.observe(&status(1,1,0), NOW + 1, &off).is_empty());
        assert!(state.observe(&status(1,1,0), NOW + 2, &AlertRules::default()).is_empty());
    }

    #[test]
    fn quiet_hours_consume_transitions_without_replaying_them() {
        let mut state = Events::default();
        let rules = AlertRules::from_lookup(|key| (key == "NIO_ALERT_QUIET")
            .then(|| "23:00-07:00".to_string()));
        let day = 20_000 * DAY_MS - SHANGHAI_OFFSET_MS;
        state.observe(&status(2,0,2), day + 22 * 3_600_000, &rules);
        assert!(state.observe(&status(1,0,0), day + 23 * 3_600_000, &rules).is_empty());
        assert!(state.observe(&status(1,0,0), day + DAY_MS + 7 * 3_600_000, &rules).is_empty());
        assert_eq!(keys(&state.observe(&status(2,0,2), day + DAY_MS + 8 * 3_600_000, &rules)), ["guard_on"]);
    }

    #[test]
    fn event_details_are_allowlisted_and_charge_start_is_independent() {
        let mut state = Events::default();
        let rules = AlertRules::default();
        state.observe(&status(2,0,2), NOW, &rules);
        let mut payload = status(3,1,2);
        payload["position_status"] = json!({"latitude":31.123456,"longitude":121.123456});
        payload["vin"] = json!("PRIVATE-VIN");
        payload["token"] = json!("PRIVATE-TOKEN");
        let result = state.observe(&payload, NOW + 1, &rules);
        assert_eq!(keys(&result), ["charge_start"]);
        assert!(result[0].body.contains("75.0%"));
        for secret in ["31.123456", "121.123456", "PRIVATE-VIN", "PRIVATE-TOKEN"] {
            assert!(!result[0].body.contains(secret));
        }
    }

    #[test]
    fn stationary_drop_requires_matching_mileage_and_a_fresh_sample() {
        let mut state = Events::default();
        let mut poll = |minutes: i64, soc: i64, mileage: i64| {
            let at = NOW + minutes * 60_000;
            let mut s = status(2, 0, 2);
            s["soc_status"]["sample_time"] = json!(at);
            s["soc_status"]["soc"] = Value::from(soc);
            s["exterior_status"]["mileage"] = Value::from(mileage);
            state.observe(&s, at, &AlertRules::default())
        };
        assert!(poll(0, 80, 100).is_empty());
        assert!(poll(30, 74, 110).is_empty());
        assert!(poll(40, 69, 110).is_empty());
        assert_eq!(keys(&poll(60, 69, 110)), ["parking_drain"]);
        assert!(poll(90, 68, 110).is_empty());
    }

    #[test]
    fn guard_counts_ignore_initial_values_resets_and_new_sessions() {
        let mut state = Events::default();
        let rules = AlertRules::default();
        let mut poll = |offset: i64, mode, count: u32| {
            let mut s = status(2, 0, mode);
            s["offcar_mode_status"]["defender_mode_warn_count"] = json!(count);
            state.observe(&s, NOW + offset, &rules)
        };
        assert!(poll(0, 2, 5).is_empty());
        let alerts = poll(1, 2, 7);
        assert_eq!(keys(&alerts), ["guard_warning"]);
        assert!(alerts[0].body.contains("新增 2 次"));
        assert!(poll(2, 2, 7).is_empty());
        assert!(poll(3, 2, 0).is_empty());
        assert_eq!(keys(&poll(4, 2, 1)), ["guard_warning"]);
        assert_eq!(keys(&poll(5, 0, 1)), ["guard_off"]);
        assert_eq!(keys(&poll(6, 2, 9)), ["guard_on"]);
    }

    #[test]
    fn window_alerts_require_lock_and_parking_and_survive_restart() {
        let mut state = Events::default();
        let rules = AlertRules::default();
        let mut s = status(2, 0, 0);
        s["window_status"] = json!({"win_front_left_posn":25,"sun_roof_posn":10,"win_rear_left_posn":255});
        assert!(state.observe(&s, NOW, &rules).is_empty());
        s["door_status"] = json!({"vehicle_lock_status":1});
        let first = state.observe(&s, NOW + 1, &rules);
        assert_eq!(keys(&first), ["window_open"]);
        assert!(first[0].body.contains("左前窗、天窗"));
        assert!(!first[0].body.contains("左后窗"));
        state = serde_json::from_value(serde_json::to_value(&state).unwrap()).unwrap();
        assert!(state.observe(&json!({}), NOW + 2, &rules).is_empty());
        assert!(state.observe(&s, NOW + 3, &rules).is_empty());
        s["window_status"]["win_front_left_posn"] = json!(0);
        assert!(state.observe(&s, NOW + 4, &rules).is_empty());
        s["window_status"]["win_front_left_posn"] = json!(10);
        let reopened = state.observe(&s, NOW + 5, &rules);
        assert_eq!(keys(&reopened), ["window_open"]);
        assert!(!reopened[0].body.contains("天窗"));
    }

    #[test]
    fn charge_fault_waits_for_quiet_hours_and_rearms_after_recovery() {
        let mut state = Events::default();
        let rules = AlertRules::from_lookup(|key| (key == "NIO_ALERT_QUIET")
            .then(|| "23:00-07:00".to_string()));
        let day = 20_000 * DAY_MS - SHANGHAI_OFFSET_MS;
        let fault = status(3, 3, 0);
        let morning = day + 7 * 3_600_000;
        assert!(state.observe(&fault, day, &rules).is_empty());
        assert_eq!(keys(&state.observe(&fault, morning, &rules)), ["charge_fault"]);
        assert!(state.observe(&json!({}), morning + 1, &rules).is_empty());
        assert!(state.observe(&fault, morning + 2, &rules).is_empty());
        assert!(state.observe(&status(2, 0, 0), morning + 3, &rules).is_empty());
        assert_eq!(keys(&state.observe(&fault, morning + 4, &rules)), ["charge_fault"]);
    }

    #[test]
    fn old_event_state_loads_with_empty_safety_fields() {
        let state: Events = serde_json::from_value(json!({
            "driving":null,"charging":null,"defending":null
        })).unwrap();
        assert_eq!(state, Events::default());
    }

    #[test]
    fn state_is_persisted_and_isolated_per_car() {
        let dir = std::env::temp_dir().join(format!("nio-event-{}", nio_auth::random_uuid()));
        let a = dir.join("a");
        let b = dir.join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let rules = AlertRules::default();
        assert!(evaluate(&a, &status(2,0,2), NOW, &rules).is_empty());
        assert_eq!(keys(&evaluate(&a, &status(1,0,0), NOW + 1, &rules)), ["vehicle_started"]);
        assert!(evaluate(&a, &status(1,0,0), NOW + 2, &rules).is_empty());
        assert!(evaluate(&b, &status(1,0,0), NOW + 2, &rules).is_empty());
        assert_eq!(keys(&evaluate(&b, &status(2,0,2), NOW + 3, &rules)), ["guard_on"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
