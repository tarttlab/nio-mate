//! Per-car sync health. Only completed polls count. Never forward upstream errors.
use crate::push::Channel;
use crate::vehicle_alerts::{dispatch, DispatchOptions};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use std::sync::Mutex;

const OLD: i64 = 12 * 3_600_000;
static LOCK: Mutex<()> = Mutex::new(());

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Health {
    last_start: i64,
    failures: u32,
    stale: u32,
    failure_reported: bool,
    stale_reported: bool,
}

type Message = (&'static str, &'static str);

fn sample_age(payload: &Value, now: i64) -> Option<i64> {
    let raw = payload.pointer("/data/status/soc_status/sample_time")?;
    let n = raw.as_f64().or_else(|| raw.as_str()?.parse().ok())?;
    if !n.is_finite() || n < 1e9 {
        return None;
    }
    let at = (if n < 1e11 { n * 1000.0 } else { n }) as i64;
    (at <= now).then(|| now - at)
}

impl Health {
    fn observe(&mut self, payload: Option<&Value>, started: i64, now: i64,
        options: &DispatchOptions) -> Vec<Message> {
        let mut messages = Vec::new();
        if started <= self.last_start {
            return messages;
        }
        self.last_start = started;
        let enabled = |kind| options.rules.wants(kind);
        let audible = options.rules.quiet_ms(now) == 0;
        if !enabled("sync_failure") {
            self.failure_reported = false;
        }
        if !enabled("sync_stale") {
            self.stale_reported = false;
        }
        let Some(payload) = payload else {
            self.failures = self.failures.saturating_add(1);
            self.stale = 0;
            if self.failures >= 3 && !self.failure_reported && audible && enabled("sync_failure") {
                self.failure_reported = true;
                messages.push(("车况同步连续失败", "连续至少 3 次同步未成功。请检查网络、登录状态和同步日志。"));
            }
            return messages;
        };
        self.failures = 0;
        if self.failure_reported && audible {
            self.failure_reported = false;
            messages.push(("车况同步已恢复", "已成功读取车辆接口，采样时间请以车况页面为准。"));
        }
        match sample_age(payload, now) {
            Some(age) if age >= OLD => {
                self.stale = self.stale.saturating_add(1);
                if self.stale >= 2 && !self.stale_reported && audible && enabled("sync_stale") {
                    self.stale_reported = true;
                    messages.push(("电量采样长时间未更新", "连续两次读取的电量采样均已满 12 小时。车辆休眠时也可能出现此情况。"));
                }
            }
            Some(_) => {
                self.stale = 0;
                if self.stale_reported && audible {
                    self.stale_reported = false;
                    messages.push(("电量采样已更新", "最新电量采样时间已回到最近 12 小时内。"));
                }
            }
            None => self.stale = 0,
        }
        messages
    }
}

pub(crate) fn record(dir: &Path, payload: Option<&Value>, started: i64, now: i64, options: &DispatchOptions) {
    let push: Vec<_> = options.push.iter()
        .filter(|c| matches!(c, Channel::Telegram { .. })).cloned().collect();
    if push.is_empty() {
        return;
    }
    let telegram = DispatchOptions {
        desktop_notify_file: None,
        push,
        ..options.clone()
    };
    let messages = {
        let _lock = LOCK.lock().unwrap_or_else(|err| err.into_inner());
        let path = dir.join("sync-health.json");
        let mut health: Health = std::fs::read(&path).ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        let messages = health.observe(payload, started, now, &telegram);
        let Ok(bytes) = serde_json::to_vec(&health) else { return };
        if nio_auth::write_private_atomic(&path, &bytes).is_err() {
            eprintln!("[sync-health] 保存同步状态失败");
            return;
        }
        messages
    };
    for (title, body) in messages {
        dispatch(dir, title, body, now, &telegram);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const NOW: i64 = 1_800_000_000_000;

    fn sample(at: i64) -> Value {
        json!({"data":{"status":{"soc_status":{"sample_time":at}}}})
    }

    #[test]
    fn failures_and_recovery_are_one_shot_across_restart() {
        let mut state = Health::default();
        let opts = DispatchOptions::default();
        for i in 1..=4 {
            let messages = state.observe(None, i, NOW, &opts);
            assert_eq!(!messages.is_empty(), i == 3);
        }
        let mut state: Health = serde_json::from_value(serde_json::to_value(state).unwrap()).unwrap();
        assert!(state.observe(Some(&sample(NOW)), 2, NOW, &opts).is_empty());
        assert_eq!(state.observe(Some(&sample(NOW)), 5, NOW, &opts)[0].0, "车况同步已恢复");
        assert!(state.observe(Some(&sample(NOW)), 6, NOW, &opts).is_empty());
    }

    #[test]
    fn stale_samples_need_confirmation_and_valid_recovery() {
        let mut state = Health::default();
        let opts = DispatchOptions::default();
        let old = sample((NOW - OLD) / 1000);
        assert!(state.observe(Some(&old), 1, NOW, &opts).is_empty());
        assert_eq!(state.observe(Some(&old), 2, NOW, &opts).len(), 1);
        assert!(state.observe(Some(&Value::Null), 3, NOW, &opts).is_empty());
        assert!(state.observe(Some(&sample(NOW + 1)), 4, NOW, &opts).is_empty());
        assert!(state.observe(Some(&old), 5, NOW, &opts).is_empty());
        assert_eq!(state.observe(Some(&sample(NOW)), 6, NOW, &opts)[0].0, "电量采样已更新");
    }

    #[test]
    fn quiet_or_disabled_warnings_do_not_generate_unpaired_recovery() {
        let mut state = Health::default();
        let opts = DispatchOptions::from_lookup(|key| match key {
            "NIO_ALERT_QUIET" => Some("23:00-07:00".into()),
            "NIO_ALERT_OFF" => Some("sync_stale".into()),
            _ => None,
        });
        let midnight = 20_000 * nio_core::DAY_MS - nio_core::SHANGHAI_OFFSET_MS;
        for i in 1..=3 {
            assert!(state.observe(None, i, midnight, &opts).is_empty());
        }
        let noon = midnight + OLD;
        for i in 4..=6 {
            assert!(state.observe(Some(&sample(midnight)), i, noon, &opts).is_empty());
        }
        assert!(state.observe(Some(&sample(noon)), 7, noon, &opts).is_empty());
    }
}
