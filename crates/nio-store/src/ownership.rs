//! Per-vehicle ownership plan. Stored in the existing vehicle_documents table.
use crate::{Result, Store, StoreError};
use nio_core::{day_bounds_from_key, local_day_key, SHANGHAI_OFFSET_MS};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const NAME: &str = "ownership_plan";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct OwnershipPlan {
    pub budget_cents: Option<u64>,
    pub service_due: Option<String>,
    pub insurance_due: Option<String>,
    pub inspection_due: Option<String>,
    pub expense_due: Option<String>,
    pub remind_days: u32,
    pub notify: bool,
    pub auto_backup: bool,
    pub telegram_queries: bool,
    pub telegram_status_enabled: bool,
    pub telegram_status_interval_hours: u32,
}

impl Default for OwnershipPlan {
    fn default() -> Self {
        Self {
            budget_cents: None,
            service_due: None,
            insurance_due: None,
            inspection_due: None,
            expense_due: None,
            remind_days: 30,
            notify: false,
            auto_backup: false,
            telegram_queries: false,
            telegram_status_enabled: false,
            telegram_status_interval_hours: 24,
        }
    }
}

fn invalid() -> StoreError {
    StoreError::Invalid("用车计划无效：请检查日期、预算、提前提醒天数及 Telegram 推送周期".into())
}

fn date_start(day: &str) -> Option<i64> {
    if day.len() != 10 || !day.is_ascii() {
        return None;
    }
    let start = day_bounds_from_key(day, SHANGHAI_OFFSET_MS)?.0;
    (local_day_key(start, SHANGHAI_OFFSET_MS) == day).then_some(start)
}

impl OwnershipPlan {
    pub fn dates(&self) -> [(&'static str, &'static str, Option<&str>); 4] {
        [
            ("service", "维保", self.service_due.as_deref()),
            ("insurance", "保险", self.insurance_due.as_deref()),
            ("inspection", "年检", self.inspection_due.as_deref()),
            ("expense", "费用", self.expense_due.as_deref()),
        ]
    }

    pub fn valid(&self) -> bool {
        self.budget_cents.is_none_or(|cents| (1..=1_000_000_000).contains(&cents))
            && (1..=90).contains(&self.remind_days)
            && matches!(self.telegram_status_interval_hours, 1 | 3 | 6 | 12 | 24)
            && self.dates().iter().all(|(_, _, date)| date.is_none_or(|day| date_start(day).is_some()))
    }

    /// At most one advance notification and one due/overdue notification per date.
    pub fn due(&self, today: &str) -> Vec<(&'static str, &'static str, &str, &'static str)> {
        let Some(now) = date_start(today) else { return Vec::new() };
        self.dates().into_iter().filter_map(|(kind, title, date)| {
            let date = date?;
            let left = (date_start(date)? - now) / nio_core::DAY_MS;
            if left <= 0 {
                Some((kind, title, date, "due"))
            } else if left <= i64::from(self.remind_days) {
                Some((kind, title, date, "advance"))
            } else {
                None
            }
        }).collect()
    }
}

impl Store {
    pub fn ownership_plan(&self, profile: &str, vehicle: &str) -> Result<OwnershipPlan> {
        let Some(saved) = self.read_document(profile, vehicle, NAME)? else {
            return Ok(OwnershipPlan::default());
        };
        let plan: OwnershipPlan = serde_json::from_value(saved).map_err(|_| invalid())?;
        if !plan.valid() { return Err(invalid()); }
        Ok(plan)
    }

    /// Partial update. Null explicitly clears a date or budget; missing keys stay unchanged.
    pub fn patch_ownership_plan(&self, profile: &str, vehicle: &str, patch: &Value, now: i64) -> Result<OwnershipPlan> {
        let patch = patch.as_object().ok_or_else(invalid)?;
        let mut raw = serde_json::to_value(self.ownership_plan(profile, vehicle)?).map_err(|_| invalid())?;
        let object = raw.as_object_mut().ok_or_else(invalid)?;
        for (key, value) in patch {
            if !object.contains_key(key) { return Err(invalid()); }
            object.insert(key.clone(), value.clone());
        }
        let plan: OwnershipPlan = serde_json::from_value(raw.clone()).map_err(|_| invalid())?;
        if !plan.valid() { return Err(invalid()); }
        self.write_document(profile, vehicle, NAME, Some(&raw), now)?;
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates_validate_and_reminders_have_two_stages() {
        let mut plan = OwnershipPlan { service_due: Some("2028-02-29".into()), remind_days: 7, ..Default::default() };
        assert!(plan.valid());
        assert!(plan.due("2028-02-21").is_empty());
        assert_eq!(plan.due("2028-02-22")[0].3, "advance");
        assert_eq!(plan.due("2028-03-01")[0].3, "due");
        plan.service_due = Some("2027-02-29".into());
        assert!(!plan.valid());
    }
}
