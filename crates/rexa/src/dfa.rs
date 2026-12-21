use crate::compile::{Inst, Program};
use crate::parse::Look;
use std::collections::HashMap;

const UNKNOWN: u32 = u32::MAX;
const DEAD: u32 = u32::MAX - 1;
const MATCHED: u32 = 1 << 31;
const LIMIT: usize = 400;
const END: usize = 128;

pub(crate) enum Outcome {
    Match(usize),
    NoMatch(usize),
    GiveUp,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    kernel: Vec<usize>,
    before: u8,
}

const WIDTH: usize = END + 1;

#[derive(Default)]
pub(crate) struct Dfa {
    owner: usize,
    states: Vec<Key>,
    table: Vec<u32>,
    starts: [u32; 4],
    ids: HashMap<Key, u32>,
    seen: Vec<u32>,
    stamp: u32,
    disabled: bool,
}

fn word(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphanumeric()
}

fn context(before: Option<u8>) -> u8 {
    match before {
        None => 0,
        Some(b'\n') => 1,
        Some(b) if word(b) => 2,
        Some(_) => 3,
    }
}

fn holds(look: Look, before: u8, after: Option<u8>) -> bool {
    let behind = before == 2;
    let ahead = after.is_some_and(word);
    match look {
        Look::StartText => before == 0,
        Look::EndText => after.is_none(),
        Look::StartLine => before <= 1,
        Look::EndLine => after.is_none_or(|b| b == b'\n'),
        Look::Word(_) => behind != ahead,
        Look::NotWord(_) => behind == ahead,
        Look::WordStart(_) => !behind && ahead,
        Look::WordEnd(_) => behind && !ahead,
    }
}

impl Dfa {
    fn prepare(&mut self, prog: &Program) {
        let owner = std::ptr::from_ref(prog) as usize;
        if self.owner != owner || self.seen.len() != prog.insts.len() {
            self.owner = owner;
            self.states.clear();
            self.ids.clear();
            self.table.clear();
            self.starts = [UNKNOWN; 4];
            self.disabled = false;
            self.seen = vec![0; prog.insts.len()];
        }
    }

    fn intern(&mut self, key: Key) -> Option<u32> {
        if let Some(&id) = self.ids.get(&key) {
            return Some(id);
        }
        if self.states.len() >= LIMIT {
            self.disabled = true;
            return None;
        }
        let id = self.states.len() as u32;
        self.ids.insert(key.clone(), id);
        self.states.push(key);
        self.table.resize(self.table.len() + WIDTH, UNKNOWN);
        Some(id)
    }

    fn step(&mut self, prog: &Program, id: u32, after: Option<u8>) -> Option<u32> {
        let key = self.states[id as usize].clone();
        self.stamp = self.stamp.wrapping_add(1);
        if self.stamp == 0 {
            self.seen.iter_mut().for_each(|s| *s = 0);
            self.stamp = 1;
        }
        let mut kernel = Vec::new();
        let mut matched = false;
        let mut stack = Vec::new();
        'threads: for &root in &key.kernel {
            stack.push(root);
            while let Some(mut pc) = stack.pop() {
                loop {
                    if self.seen[pc] == self.stamp {
                        break;
                    }
                    self.seen[pc] = self.stamp;
                    let consumed = match &prog.insts[pc] {
                        Inst::Jmp(t) => {
                            pc = *t;
                            continue;
                        }
                        Inst::Split(a, b) => {
                            stack.push(*b);
                            pc = *a;
                            continue;
                        }
                        Inst::Save(_) => {
                            pc += 1;
                            continue;
                        }
                        Inst::Look(l) => {
                            if !holds(*l, key.before, after) {
                                break;
                            }
                            pc += 1;
                            continue;
                        }
                        Inst::Match => {
                            matched = true;
                            break 'threads;
                        }
                        Inst::Char(ch) => after.is_some_and(|b| *ch == char::from(b)),
                        Inst::Class(k) => after.is_some_and(|b| match prog.ascii.get(*k) {
                            Some(bits) => bits >> u32::from(b) & 1 != 0,
                            None => prog.classes[*k].matches(char::from(b)),
                        }),
                    };
                    if consumed {
                        kernel.push(pc + 1);
                    }
                    break;
                }
            }
        }
        let next = if kernel.is_empty() { DEAD } else { self.intern(Key { kernel, before: context(after) })? };
        let value = if next == DEAD { DEAD & !MATCHED } else { next } | if matched { MATCHED } else { 0 };
        self.table[id as usize * WIDTH + after.map_or(END, usize::from)] = value;
        Some(value)
    }

    pub(crate) fn run(&mut self, prog: &Program, hay: &[u8], start: usize, earliest: bool) -> Outcome {
        self.prepare(prog);
        if self.disabled {
            return Outcome::GiveUp;
        }
        let before = context(start.checked_sub(1).map(|i| hay[i]));
        if start > 0 && !hay[start - 1].is_ascii() {
            return Outcome::GiveUp;
        }
        let mut id = self.starts[usize::from(before)];
        if id == UNKNOWN {
            let Some(new) = self.intern(Key { kernel: vec![0], before }) else { return Outcome::GiveUp };
            id = new;
            self.starts[usize::from(before)] = new;
        }
        let mut found = None;
        let mut at = start;
        loop {
            let after = hay.get(at).copied();
            if after.is_some_and(|b| !b.is_ascii()) {
                return Outcome::GiveUp;
            }
            let mut value = self.table[id as usize * WIDTH + after.map_or(END, usize::from)];
            if value == UNKNOWN {
                match self.step(prog, id, after) {
                    Some(v) => value = v,
                    None => return Outcome::GiveUp,
                }
            }
            if value & MATCHED != 0 {
                found = Some(at);
                if earliest {
                    break;
                }
            }
            let next = value & !MATCHED;
            if next == DEAD & !MATCHED || after.is_none() {
                break;
            }
            id = next;
            at += 1;
        }
        match found {
            Some(end) => Outcome::Match(end),
            None => Outcome::NoMatch(at),
        }
    }
}
