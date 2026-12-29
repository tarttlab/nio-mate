//! Verified backups. SHA-256 detects corruption, not malicious replacement or confidentiality loss.
use nio_core::{local_day_key, DAY_MS, SHANGHAI_OFFSET_MS};
use nio_store::Store;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const MAX_BYTES: usize = 64_000_000;
const FORMAT: &str = "nio-mate-verified-backup";

fn digest(payload: &str) -> String {
    format!("{:x}", Sha256::digest(payload.as_bytes()))
}

pub fn seal(bundle: &Value) -> Result<Value, String> {
    let payload = serde_json::to_string(bundle).map_err(|_| "备份序列化失败")?;
    let checksum = digest(&payload);
    let envelope = json!({"ok": true, "format": FORMAT, "version": 1, "sha256": checksum, "payload": payload});
    if serde_json::to_vec(&envelope).map_err(|_| "备份序列化失败")?.len() > MAX_BYTES {
        return Err("备份超过 64 MB，未保存".into());
    }
    Ok(envelope)
}

/// Verify exact UTF-8 payload bytes before parsing or modifying any records.
pub fn unseal(envelope: &Value) -> Result<Value, String> {
    if envelope["format"] != FORMAT || envelope["version"] != 1 {
        return Err("不支持的校验备份版本".into());
    }
    let payload = envelope["payload"].as_str().ok_or("备份缺少数据")?;
    if payload.len() > MAX_BYTES || envelope["sha256"].as_str() != Some(digest(payload).as_str()) {
        return Err("备份完整性校验失败，未恢复任何数据".into());
    }
    let bundle: Value = serde_json::from_str(payload).map_err(|_| "备份格式错误")?;
    if bundle["format"] != "nio-mate-backup" || bundle["version"] != 2 || !bundle["database"].is_object() || !bundle["files"].is_object() {
        return Err("备份结构不正确，未恢复任何数据".into());
    }
    Ok(bundle)
}

fn folder(db: &Path, profile: &str, vehicle: &str) -> PathBuf {
    db.join("verified-backups").join(nio_auth::vehicle_key(profile, vehicle))
}

fn read(path: &Path, profile: &str, vehicle: &str) -> Option<(i64, Value)> {
    if std::fs::metadata(path).ok()?.len() > MAX_BYTES as u64 { return None; }
    let envelope: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let bundle = unseal(&envelope).ok()?;
    if bundle["database"]["profile"] != profile || bundle["database"]["vehicleId"] != vehicle { return None; }
    Some((bundle["exportedAt"].as_i64()?, envelope))
}

/// Seven rolling daily slots, one immutable verified snapshot per vehicle and Shanghai day.
/// Only the automatic slot is replaced; downloaded/manual backups are never touched.
pub fn daily(store: &Store, db: &Path, profile: &str, vehicle: &str, now: i64) -> Result<(), String> {
    let dir = folder(db, profile, vehicle);
    let slot = (now + SHANGHAI_OFFSET_MS).div_euclid(DAY_MS).rem_euclid(7);
    let file = dir.join(format!("daily-{slot}.json"));
    let today = local_day_key(now, SHANGHAI_OFFSET_MS);
    if read(&file, profile, vehicle).is_some_and(|(at, _)| local_day_key(at, SHANGHAI_OFFSET_MS) == today) {
        return Ok(());
    }
    let database = store.export_vehicle(profile, vehicle).map_err(|e| e.to_string())?;
    let envelope = seal(&json!({
        "ok": true, "format": "nio-mate-backup", "version": 2,
        "exportedAt": now, "files": {}, "database": database
    }))?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec(&envelope).map_err(|e| e.to_string())?;
    nio_auth::write_private_atomic(&file, &bytes).map_err(|e| e.to_string())?;
    if read(&file, profile, vehicle).is_none() {
        return Err("自动备份写入后校验失败".into());
    }
    Ok(())
}

pub fn latest(db: &Path, profile: &str, vehicle: &str) -> Option<Value> {
    let dir = folder(db, profile, vehicle);
    (0..7).filter_map(|slot| read(&dir.join(format!("daily-{slot}.json")), profile, vehicle))
        .max_by_key(|(at, _)| *at).map(|(_, envelope)| envelope)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn automatic_snapshot_is_scoped_and_rotated() {
        let dir = std::env::temp_dir().join(format!("nio-recovery-{}", nio_auth::random_uuid()));
        let store = Store::open_data_dir(&dir).unwrap();
        let now = 1_800_000_000_000;
        for day in 0..9 {
            daily(&store, &dir, "p1", "v1", now + day * DAY_MS).unwrap();
        }
        assert_eq!(std::fs::read_dir(folder(&dir, "p1", "v1")).unwrap().count(), 7);
        let newest = unseal(&latest(&dir, "p1", "v1").unwrap()).unwrap();
        assert_eq!(newest["exportedAt"], json!(now + 8 * DAY_MS));
        assert!(latest(&dir, "p2", "v1").is_none());
        assert!(latest(&dir, "p1", "v2").is_none());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn corruption_and_wrong_structure_are_rejected() {
        let bundle = json!({"format":"nio-mate-backup","version":2,"files":{},"database":{}});
        let mut wrapped = seal(&bundle).unwrap();
        assert_eq!(unseal(&wrapped).unwrap(), bundle);
        wrapped["payload"] = json!("{}");
        assert!(unseal(&wrapped).is_err());
        assert!(unseal(&seal(&json!({})).unwrap()).is_err());
    }
}
