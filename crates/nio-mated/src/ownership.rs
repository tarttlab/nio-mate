//! Checks explicit owner-entered due dates; uses existing notification channels and quiet hours.
use crate::fetch::env_file_path;
use crate::persist::current_timestamp;
use crate::vehicle_alerts::{enqueue_desktop_notification, DispatchOptions};
use crate::DaemonConfig;
use nio_api::AppState;
use nio_core::{local_day_key, SHANGHAI_OFFSET_MS};
use nio_store::{ownership::OwnershipPlan, Store};
use serde_json::json;
use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const SENT: &str = "ownership_notices";

fn remember(db: &std::path::Path, profile: &str, vehicle: &str, sent: &BTreeSet<String>, now: i64) -> bool {
    Store::open_data_dir(db).and_then(|store| store.write_document(profile, vehicle, SENT, Some(&json!(sent)), now)).is_ok()
}

async fn send_due(db: &std::path::Path, profile: &str, vehicle: &str, car_name: &str, plan: &OwnershipPlan,
    options: &DispatchOptions, now: i64) {
    if !plan.notify || !options.rules.wants("ownership") || options.rules.quiet_ms(now) > 0 {
        return;
    }
    let today = local_day_key(now, SHANGHAI_OFFSET_MS);
    let Ok(saved) = Store::open_data_dir(db).and_then(|store| store.read_document(profile, vehicle, SENT)) else { return };
    let mut sent: BTreeSet<String> = match saved {
        Some(value) => match serde_json::from_value(value) {
            Ok(keys) => keys,
            Err(_) => return,
        },
        None => BTreeSet::new(),
    };
    // Retain dedupe markers only for the dates still configured. Only the car display name and due date are sent to configured channels.
    let active: Vec<String> = plan.dates().into_iter().filter_map(|(kind, _, date)| {
        date.map(|date| format!("{kind}:{date}:"))
    }).collect();
    sent.retain(|key| active.iter().any(|prefix| key.starts_with(prefix)));
    for (kind, title, date, stage) in plan.due(&today) {
        let message = format!("{car_name} · {title}提醒：{date}{}", if date < today.as_str() { "（已逾期）" } else if date == today.as_str() { "（今天到期）" } else { "（即将到期）" });
        let prefix = format!("{kind}:{date}:{stage}");
        if let Some(queue) = &options.desktop_notify_file {
            let key = format!("{prefix}:desktop");
            if !sent.contains(&key) && enqueue_desktop_notification(queue, "用车计划", &message, "ownership", now).is_some() {
                sent.insert(key);
                if !remember(db, profile, vehicle, &sent, now) { return; }
            }
        }
        for channel in &options.push {
            let key = format!("{prefix}:{}", channel.name());
            if !sent.contains(&key) && channel.send("用车计划", &message, "ownership", now).await.is_ok() {
                sent.insert(key);
                if !remember(db, profile, vehicle, &sent, now) { return; }
            }
        }
    }
}

pub(crate) async fn run(config: DaemonConfig, state: Arc<AppState>, cancel: Arc<AtomicBool>) {
    let db = config.data_dir.join("data");
    let mut backed = HashSet::new();
    let mut failed = HashSet::new();
    let mut last_day = String::new();
    while !cancel.load(Ordering::Relaxed) {
        let now = current_timestamp();
        let today = local_day_key(now, SHANGHAI_OFFSET_MS);
        if today != last_day {
            backed.clear();
            last_day = today.clone();
        }
        let login = {
            let core = state.core.lock().unwrap();
            core.session.account().filter(|_| core.session.has_active_account()).map(|account| account.login.clone())
        };
        if let Some(login) = login {
            let profile = login.profile;
            let env = crate::change::job_env(&env_file_path(&config, &profile));
            let mut options = DispatchOptions::from_lookup(|key| env.get(key).cloned());
            options.desktop_notify_file.get_or_insert(db.join(nio_api::NOTICES_FILE));
            for car in login.cars {
                if cancel.load(Ordering::Relaxed) { break; }
                // Stop if the signed-in account changed while the job was working.
                let still_active = {
                    let core = state.core.lock().unwrap();
                    core.session.has_active_account() && core.session.account().is_some_and(|account| account.login.profile == profile)
                };
                if !still_active { break; }
                let db_dir = db.clone();
                let owner = profile.clone();
                let vehicle = car.id.clone();
                let key = nio_auth::vehicle_key(&profile, &car.id);
                let needs_backup = !backed.contains(&key);
                // A backup may be large. Keep SQLite/export work off the async executor.
                let result = tokio::task::spawn_blocking(move || {
                    let store = Store::open_data_dir(&db_dir).ok()?;
                    let plan = store.ownership_plan(&owner, &vehicle).ok()?;
                    let successful = if needs_backup && plan.auto_backup {
                        match crate::recovery::daily(&store, &db_dir, &owner, &vehicle, now) {
                            Ok(()) => true,
                            Err(_) => { eprintln!("[nio-mated] 自动备份失败，将重试"); false }
                        }
                    } else { false };
                    Some((plan, successful))
                }).await;
                if let Ok(Some((plan, successful))) = result {
                    if successful { backed.insert(key.clone()); }
                    if cancel.load(Ordering::Relaxed) { break; }
                    let still_active = {
                        let core = state.core.lock().unwrap();
                        core.session.has_active_account() && core.session.account().is_some_and(|account| account.login.profile == profile)
                    };
                    if !still_active { break; }
                    if !plan.auto_backup {
                        failed.remove(&key);
                    } else if options.rules.wants("backup_failure") && options.rules.quiet_ms(now) == 0 {
                        let ok = backed.contains(&key);
                        if ok == failed.contains(&key) {
                            let title = if ok { "自动备份已恢复" } else { "自动备份失败" };
                            let body = if ok { "本日快照已通过读取校验。" } else { "请检查可用空间、目录权限和备份大小。下一轮将重试。" };
                            let dir = crate::vehicle_extra::resolve_extra_data_dir(&db, &profile, Some(&car.id));
                            let mut alerts = options.clone();
                            alerts.car = Some(car.name.clone());
                            crate::vehicle_alerts::dispatch(&dir, title, body, now, &alerts);
                            if ok { failed.remove(&key); } else { failed.insert(key.clone()); }
                        }
                    }
                    send_due(&db, &profile, &car.id, &car.name, &plan, &options, now).await;
                    if plan.telegram_status_enabled {
                        crate::telegram_status::tick(&db, &profile, &car, &options, &state, &cancel).await;
                    }
                }
            }
        }
        // Failed deliveries can retry next tick; successful destinations are recorded separately.
        tokio::time::sleep(Duration::from_secs(15 * 60)).await;
    }
}
