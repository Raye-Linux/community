//! Live delivery. Channel events go to every open page; personal events
//! (a friend request, a ban) go to the pages of one account only.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::Value;
use tokio::sync::{broadcast, mpsc};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub enum Personal {
    Event(Value),
    /// Close the connection (the account was banned or signed out).
    Close(Value),
}

pub struct Hub {
    pub all: broadcast::Sender<Value>,
    people: Mutex<HashMap<Uuid, Vec<(u64, mpsc::UnboundedSender<Personal>)>>>,
    next: Mutex<u64>,
}

impl Default for Hub {
    fn default() -> Self {
        Hub { all: broadcast::channel(1024).0, people: Mutex::default(), next: Mutex::new(0) }
    }
}

impl Hub {
    /// Registers a connection; true when it is the account's first one
    /// (the account just came online).
    pub fn join(&self, who: Uuid) -> (u64, mpsc::UnboundedReceiver<Personal>, bool) {
        let (tx, rx) = mpsc::unbounded_channel();
        let id = {
            let mut n = self.next.lock().unwrap();
            *n += 1;
            *n
        };
        let mut p = self.people.lock().unwrap();
        let list = p.entry(who).or_default();
        let first = list.is_empty();
        list.push((id, tx));
        (id, rx, first)
    }

    /// True when it was the account's last connection.
    pub fn leave(&self, who: Uuid, id: u64) -> bool {
        let mut p = self.people.lock().unwrap();
        let Some(list) = p.get_mut(&who) else { return false };
        list.retain(|(i, _)| *i != id);
        if list.is_empty() {
            p.remove(&who);
            true
        } else {
            false
        }
    }

    pub fn online(&self, who: &Uuid) -> bool {
        self.people.lock().unwrap().contains_key(who)
    }

    pub fn to(&self, who: &Uuid, msg: Personal) {
        if let Some(list) = self.people.lock().unwrap().get(who) {
            for (_, tx) in list {
                let _ = tx.send(msg.clone());
            }
        }
    }

    pub fn everyone(&self, event: Value) {
        let _ = self.all.send(event);
    }
}
