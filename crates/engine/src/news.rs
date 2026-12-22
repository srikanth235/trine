//! Tells whoever asks as soon as something is different, so that nobody has to look every second.
use crate::engine::lock;
use std::{
    sync::{Condvar, Mutex},
    time::Duration,
};

pub struct News {
    /// Goes up with each change of anything that a request can show. It is never 0, so that one
    /// who asks for the first time gets an answer at once.
    number: Mutex<u64>,
    changed: Condvar,
}
impl Default for News {
    fn default() -> Self {
        Self {
            number: Mutex::new(1),
            changed: Condvar::new(),
        }
    }
}
impl News {
    pub fn tell(&self) {
        *lock(&self.number) += 1;
        self.changed.notify_all();
    }
    /// The number now, once it isn't `since` any more. After `patience`, whatever it is.
    pub fn wait(&self, since: u64, patience: Duration) -> u64 {
        let number = lock(&self.number);
        let same = |now: &mut u64| *now == since;
        match self.changed.wait_timeout_while(number, patience, same) {
            Ok((number, _)) => *number,
            Err(e) => *e.into_inner().0,
        }
    }
}
