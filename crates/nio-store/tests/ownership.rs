use nio_store::{ownership::OwnershipPlan, Store};
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn ownership_plan_is_scoped_validated_and_partially_updated() {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("nio-ownership-{}-{nonce}", std::process::id()));
    let store = Store::open_data_dir(&dir).unwrap();
    assert_eq!(store.ownership_plan("p1", "v1").unwrap(), OwnershipPlan::default());
    let initial = store.patch_ownership_plan("p1", "v1", &json!({"budgetCents": 200000, "insuranceDue": "2028-02-29"}), 1).unwrap();
    assert_eq!(initial.budget_cents, Some(200000));
    assert!(!initial.telegram_status_enabled);
    assert_eq!(initial.telegram_status_interval_hours, 24);
    let updated = store.patch_ownership_plan("p1", "v1", &json!({"notify": true, "telegramStatusEnabled": true, "telegramStatusIntervalHours": 6}), 2).unwrap();
    assert_eq!(updated.insurance_due.as_deref(), Some("2028-02-29"));
    assert!(updated.notify);
    assert!(updated.telegram_status_enabled);
    assert_eq!(updated.telegram_status_interval_hours, 6);
    for invalid in [json!({"insuranceDue": "2027-02-29"}), json!({"remindDays": 0}), json!({"budgetCents": -1}), json!({"unknown": true}), json!({"telegramStatusIntervalHours": 0}), json!({"telegramStatusIntervalHours": 2}), json!({"telegramStatusEnabled": "true"})] {
        assert!(store.patch_ownership_plan("p1", "v1", &invalid, 3).is_err());
    }
    assert_eq!(store.ownership_plan("p1", "v1").unwrap(), updated);
    for (profile, vehicle) in [("p2", "v1"), ("p1", "v2")] {
        assert_eq!(store.ownership_plan(profile, vehicle).unwrap(), OwnershipPlan::default());
    }
    let cleared = store.patch_ownership_plan("p1", "v1", &json!({"insuranceDue": null}), 4).unwrap();
    assert!(cleared.insurance_due.is_none());
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}
