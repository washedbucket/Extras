//! Compiles the syntax tree into a small instruction program for the Pike VM, and pulls out the facts the
//! search loop uses to skip ahead (a literal prefix, the set of possible first characters, start anchoring).

use crate::class::Class;
use crate::parse::{Look, Node};

#[derive(Clone, Debug)]
pub(crate) enum Inst {
    Char(char),
    Class(usize),
    /// Try the first target before the second.
    Split(usize, usize),
    Jmp(usize),
    Save(usize),
    Look(Look),
    Match,
}

#[derive(Clone, Debug)]
pub(crate) struct Program {
    pub(crate) insts: Vec<Inst>,
    pub(crate) classes: Vec<Class>,
    pub(crate) nslots: usize,
    /// Text every match starts with.
    pub(crate) prefix: String,
    /// ASCII characters a match can start with, when every match starts with an ASCII character.
    pub(crate) first: Option<[bool; 256]>,
    /// For each class, which ASCII characters it holds, so the common case is one bit test.
    pub(crate) ascii: Vec<u128>,
    pub(crate) anchored: bool,
    pub(crate) heads: Option<[[u8; 2]; 2]>,
}

struct Compiler {
    insts: Vec<Inst>,
    classes: Vec<Class>,
    limit: usize,
}

pub(crate) fn compile(node: &Node, ngroups: usize, size_limit: usize) -> Result<Program, usize> {
    let mut c = Compiler { insts: Vec::new(), classes: Vec::new(), limit: size_limit };
    c.push(Inst::Save(0))?;
    c.node(node)?;
    c.push(Inst::Save(1))?;
    c.push(Inst::Match)?;
    let mut prefix = String::new();
    literal_prefix(node, &mut prefix);
    let first = first_set(&c.insts, &c.classes);
    let heads = head_pair(&c.insts, &c.classes);
    let ascii = c
        .classes
        .iter()
        .map(|class| (0..128u8).filter(|&b| class.matches(b as char)).fold(0u128, |bits, b| bits | 1 << b))
        .collect();
    Ok(Program {
        ascii,
        insts: c.insts,
        classes: c.classes,
        nslots: ngroups * 2,
        prefix,
        first,
        heads,
        anchored: anchored(node),
    })
}

impl Compiler {
    fn push(&mut self, inst: Inst) -> Result<usize, usize> {
        // Current limit: size is estimated from the instruction count, upgrade if limits must match regex byte for byte.
        if (self.insts.len() + 1) * std::mem::size_of::<Inst>() > self.limit {
            return Err(self.limit);
        }
        self.insts.push(inst);
        Ok(self.insts.len() - 1)
    }

    fn patch_split(&mut self, at: usize, a: usize, b: usize) {
        self.insts[at] = Inst::Split(a, b);
    }

    fn node(&mut self, node: &Node) -> Result<(), usize> {
        match node {
            Node::Empty => {}
            Node::Char(ch) => {
                self.push(Inst::Char(*ch))?;
            }
            Node::Class(cls) => {
                self.classes.push(cls.clone());
                self.push(Inst::Class(self.classes.len() - 1))?;
            }
            Node::Look(l) => {
                self.push(Inst::Look(*l))?;
            }
            Node::Group(i, inner) => {
                self.push(Inst::Save(i * 2))?;
                self.node(inner)?;
                self.push(Inst::Save(i * 2 + 1))?;
            }
            Node::Concat(items) => {
                for item in items {
                    self.node(item)?;
                }
            }
            Node::Alt(branches) => {
                let mut jumps = Vec::new();
                for (k, b) in branches.iter().enumerate() {
                    if k + 1 == branches.len() {
                        self.node(b)?;
                    } else {
                        let split = self.push(Inst::Split(0, 0))?;
                        self.node(b)?;
                        jumps.push(self.push(Inst::Jmp(0))?);
                        let next = self.insts.len();
                        self.patch_split(split, split + 1, next);
                    }
                }
                let end = self.insts.len();
                for j in jumps {
                    self.insts[j] = Inst::Jmp(end);
                }
            }
            Node::Repeat { node, min, max, greedy } => {
                let fixed = match max {
                    None if *min > 0 => min - 1,
                    _ => *min,
                };
                for _ in 0..fixed {
                    self.node(node)?;
                }
                match max {
                    None => {
                        if *min > 0 {
                            // `x+`: one more copy that loops back on itself.
                            let start = self.insts.len();
                            self.node(node)?;
                            let split = self.push(Inst::Split(0, 0))?;
                            let (a, b) = if *greedy { (start, split + 1) } else { (split + 1, start) };
                            self.patch_split(split, a, b);
                        } else {
                            let split = self.push(Inst::Split(0, 0))?;
                            self.node(node)?;
                            self.push(Inst::Jmp(split))?;
                            let out = self.insts.len();
                            let (a, b) = if *greedy { (split + 1, out) } else { (out, split + 1) };
                            self.patch_split(split, a, b);
                        }
                    }
                    Some(max) => {
                        let mut splits = Vec::new();
                        for _ in *min..*max {
                            splits.push(self.push(Inst::Split(0, 0))?);
                            self.node(node)?;
                        }
                        let out = self.insts.len();
                        for s in splits {
                            let (a, b) = if *greedy { (s + 1, out) } else { (out, s + 1) };
                            self.patch_split(s, a, b);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

/// Appends the literal text every match must start with; returns whether `node` was entirely literal.
fn literal_prefix(node: &Node, out: &mut String) -> bool {
    match node {
        Node::Empty | Node::Look(_) => true,
        Node::Char(c) => {
            out.push(*c);
            true
        }
        Node::Group(_, inner) => literal_prefix(inner, out),
        Node::Concat(items) => items.iter().all(|i| literal_prefix(i, out)),
        _ => false,
    }
}

fn anchored(node: &Node) -> bool {
    match node {
        Node::Look(Look::StartText) => true,
        Node::Group(_, inner) => anchored(inner),
        Node::Concat(items) => items.iter().find(|i| !matches!(i, Node::Empty)).is_some_and(anchored),
        Node::Alt(branches) => branches.iter().all(anchored),
        _ => false,
    }
}

/// The bytes a match can start with, from the zero-width closure of the start; `None` if the empty string can
/// match. A class that reaches past ASCII admits every non-ASCII byte.
fn head_pair(insts: &[Inst], classes: &[Class]) -> Option<[[u8; 2]; 2]> {
    let mut heads = insts.iter().skip_while(|inst| matches!(inst, Inst::Save(_))).map_while(|inst| match inst {
        Inst::Char(c) if c.is_ascii() => Some([*c as u8; 2]),
        Inst::Class(k) => match &classes[*k] {
            Class::Ranges(ranges) => {
                let mut held = ranges.iter().flat_map(|&(low, high)| (u32::from(low)..=u32::from(high)).take(3));
                let one = held.next()?;
                let two = held.next().unwrap_or(one);
                (held.next().is_none() && one < 128 && two < 128).then_some([one as u8, two as u8])
            }
            _ => None,
        },
        _ => None,
    });
    Some([heads.next()?, heads.next()?])
}

fn first_set(insts: &[Inst], classes: &[Class]) -> Option<[bool; 256]> {
    let mut set = [false; 256];
    let mut seen = vec![false; insts.len()];
    let mut stack = vec![0];
    while let Some(pc) = stack.pop() {
        if std::mem::replace(&mut seen[pc], true) {
            continue;
        }
        match &insts[pc] {
            Inst::Match => return None,
            Inst::Char(c) => {
                set[c.encode_utf8(&mut [0; 4]).as_bytes()[0] as usize] = true;
            }
            Inst::Class(k) => {
                let cls = &classes[*k];
                if !cls.ascii_only() {
                    set[128..].fill(true);
                }
                for (b, slot) in set.iter_mut().enumerate().take(128) {
                    if cls.matches(b as u8 as char) {
                        *slot = true;
                    }
                }
            }
            Inst::Split(a, b) => {
                stack.push(*b);
                stack.push(*a);
            }
            Inst::Jmp(t) => stack.push(*t),
            Inst::Save(_) | Inst::Look(_) => stack.push(pc + 1),
        }
    }
    Some(set)
}
