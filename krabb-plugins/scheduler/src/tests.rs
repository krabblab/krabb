mod durability;

mod control;

mod persistence;
mod runs;
mod schedules;
mod timing;

use super::{
    BYTE_LIMIT, LIMIT, TEXT_LIMIT, Task, Tasks, call, call_at, gated, load_at, load_with_legacy_at,
    next, now, parse_field, path, persist_at, timezone, validate_cron, validate_zone,
};

use krabb_core::types::Request;
use serde_json::json;

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

fn tasks() -> Arc<Mutex<Tasks>> {
    Arc::new(Mutex::new(BTreeMap::new()))
}
