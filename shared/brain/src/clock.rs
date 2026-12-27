//! Today's date, for stamping notes.

use hefest_core::model::note::civil;

pub fn today_days() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| (d.as_secs() / 86_400) as i64)
}

pub fn today() -> String {
    civil(today_days())
}
