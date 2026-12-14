// jitterbuffer.rs

use std::collections::BTreeMap;

pub enum Pop {
    NotReady,
    Missing,
    Frame(Vec<i16>),
}

pub struct JitterBuffer {
    frames: BTreeMap<u64, Vec<i16>>,
    next: Option<u64>,
    target: usize,
}

impl JitterBuffer {
    pub fn new(target: usize) -> Self {
        Self {
            frames: BTreeMap::new(),
            next: None,
            target: target.max(1),
        }
    }

    pub fn push(&mut self, seq: u64, pcm: Vec<i16>) {
        if let Some(n) = self.next {
            if seq < n {
                if n - seq > 200 {
                    self.reset();
                } else {
                    return;
                }
            } else if seq > n + 200 {
                self.reset();
            }
        }

        self.frames.insert(seq, pcm);
        if self.next.is_none() && self.frames.len() >= self.target {
            self.next = self.frames.keys().next().copied();
        }

        while self.frames.len() > self.target + 100 {
            self.frames.pop_first();
            if let Some((&first, _)) = self.frames.first_key_value() {
                if let Some(n) = self.next {
                    if first > n {
                        self.next = Some(first);
                    }
                }
            }
        }
    }

    pub fn pop(&mut self) -> Pop {
        let Some(n) = self.next else {
            return Pop::NotReady;
        };
        self.next = Some(n + 1);
        match self.frames.remove(&n) {
            Some(frame) => Pop::Frame(frame),
            None => {
                if self.frames.is_empty() {
                    self.next = None;
                }
                Pop::Missing
            }
        }
    }

    fn reset(&mut self) {
        self.frames.clear();
        self.next = None;
    }
}
