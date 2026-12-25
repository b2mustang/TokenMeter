//! Synthetic end-to-end capture and import through one private profile.
use std::{fs, path::PathBuf};

use serde_json::{Value, json};
use tokenmeter_claude::collector::{capture, initialize, read};
use uuid::Uuid;

struct Profile {
    dir: PathBuf,
    source: Uuid,
}
impl Profile {
    fn new() -> Self {
        let source = Uuid::new_v4();
        let dir = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("TokenMeter collector fixture {source}"));
        initialize(&dir, source).unwrap();
        Self { dir, source }
    }
    fn capture(&self, version: &str, used: u32) {
        let callback = json!({
            "version": version,
            "rate_limits": {"five_hour": {"used_percentage": used, "resets_at": 1_800_000_000}},
        });
        capture(&self.dir, self.source, callback.to_string().as_bytes()).unwrap();
    }
    fn read(&self) -> Value {
        serde_json::to_value(read(&self.dir, self.source).unwrap()).unwrap()
    }
}
impl Drop for Profile {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.dir).unwrap();
    }
}

#[test]
fn readings_keep_the_producer_version_and_its_review_state_after_the_queue_drains() {
    let profile = Profile::new();
    let empty = profile.read();
    assert_eq!(empty["producer_version"], Value::Null);
    assert_eq!(empty["producer_version_reviewed"], Value::Null);

    for (version, used, reviewed) in [("2.1.333", 20, true), ("2.1.339", 30, false)] {
        profile.capture(version, used);
        // The second read finds an empty queue and must qualify the stored value.
        for _ in 0..2 {
            let view = profile.read();
            assert_eq!(view["producer_version"], version);
            assert_eq!(view["producer_version_reviewed"], reviewed);
            assert_eq!(view["five_hour"]["used_scale4"], used * 10_000);
            assert_eq!(view["attribution"], "unknown");
            assert_eq!(view["five_hour"]["stale"], true);
        }
    }
}
