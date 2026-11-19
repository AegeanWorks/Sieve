//! Thompson construction: AST to NFA program.
//!
//! Each [`Frag`] carries a list of *patches* — instruction operands that still
//! need to be pointed at the next fragment. This keeps compilation correct in
//! every context (concatenation, alternation branches, repetition) without
//! relying on fall-through position.

use crate::ast::{Ast, Flags};
use crate::program::{Assert, Inst, Program};

#[derive(Clone, Copy, Debug)]
enum Patch {
    First(usize),
    Second(usize),
    Target(usize),
}

#[derive(Debug)]
struct Frag {
    start: usize,
    outs: Vec<Patch>,
}

pub fn compile(ast: &Ast, groups: usize, source: &str) -> Program {
    let mut compiler = Compiler {
        insts: Vec::new(),
        flags: Flags::default(),
    };
    compiler.emit(Inst::Save(0));
    let body = compiler.node(ast);
    let save_end = compiler.emit(Inst::Save(1));
    compiler.apply(&body.outs, save_end);
    compiler.emit(Inst::Match);
    Program {
        insts: compiler.insts,
        groups,
        source: source.to_string(),
    }
}

struct Compiler {
    insts: Vec<Inst>,
    /// Kept so the compiler can be extended with flag-aware peepholes; the AST
    // already stores the flags needed for each node.
    #[allow(dead_code)]
    flags: Flags,
}

impl Compiler {
    fn emit(&mut self, inst: Inst) -> usize {
        let pc = self.insts.len();
        self.insts.push(inst);
        pc
    }

    fn apply(&mut self, patches: &[Patch], target: usize) {
        for patch in patches {
            match *patch {
                Patch::First(pc) => {
                    if let Inst::Split(a, _) = &mut self.insts[pc] {
                        *a = target;
                    }
                }
                Patch::Second(pc) => {
                    if let Inst::Split(_, b) = &mut self.insts[pc] {
                        *b = target;
                    }
                }
                Patch::Target(pc) => {
                    if let Inst::Jmp(t) = &mut self.insts[pc] {
                        *t = target;
                    }
                }
            }
        }
    }

    fn set_first(&mut self, pc: usize, target: usize) {
        if let Inst::Split(a, _) = &mut self.insts[pc] {
            *a = target;
        }
    }

    fn set_second(&mut self, pc: usize, target: usize) {
        if let Inst::Split(_, b) = &mut self.insts[pc] {
            *b = target;
        }
    }

    fn empty(&self) -> Frag {
        Frag {
            start: self.insts.len(),
            outs: Vec::new(),
        }
    }

    fn node(&mut self, ast: &Ast) -> Frag {
        match ast {
            Ast::Empty => self.empty(),
            Ast::Literal { ch, ignore_case } => {
                let pc = self.emit(Inst::Char {
                    ch: *ch,
                    ignore_case: *ignore_case,
                });
                Frag {
                    start: pc,
                    outs: Vec::new(),
                }
            }
            Ast::Dot { dot_all } => {
                let pc = self.emit(Inst::Any { dot_all: *dot_all });
                Frag {
                    start: pc,
                    outs: Vec::new(),
                }
            }
            Ast::Class(class) => {
                let pc = self.emit(Inst::Class(class.clone()));
                Frag {
                    start: pc,
                    outs: Vec::new(),
                }
            }
            Ast::Start { multi_line } => {
                let which = if *multi_line {
                    Assert::StartLine
                } else {
                    Assert::Start
                };
                let pc = self.emit(Inst::Assert(which));
                Frag {
                    start: pc,
                    outs: Vec::new(),
                }
            }
            Ast::End { multi_line } => {
                let which = if *multi_line {
                    Assert::EndLine
                } else {
                    Assert::End
                };
                let pc = self.emit(Inst::Assert(which));
                Frag {
                    start: pc,
                    outs: Vec::new(),
                }
            }
            Ast::WordBoundary(is_boundary) => {
                let which = if *is_boundary {
                    Assert::WordBoundary
                } else {
                    Assert::NotWordBoundary
                };
                let pc = self.emit(Inst::Assert(which));
                Frag {
                    start: pc,
                    outs: Vec::new(),
                }
            }
            Ast::Concat(nodes) => {
                if nodes.is_empty() {
                    return self.empty();
                }
                let mut result = self.node(&nodes[0]);
                for node in &nodes[1..] {
                    let frag = self.node(node);
                    let outs = result.outs.clone();
                    self.apply(&outs, frag.start);
                    result.outs = frag.outs;
                }
                result
            }
            Ast::Alt(branches) => self.alt(branches),
            Ast::Repeat {
                node,
                min,
                max,
                greedy,
            } => self.repeat(node, *min, *max, *greedy),
            Ast::Group { index, node } => match index {
                None => self.node(node),
                Some(group) => {
                    let open = self.emit(Inst::Save(2 * group));
                    let inner = self.node(node);
                    let close = self.emit(Inst::Save(2 * group + 1));
                    let outs = inner.outs.clone();
                    self.apply(&outs, close);
                    // The closing Save always follows the body in the stream,
                    // so there is nothing left for the caller to patch.
                    Frag {
                        start: open,
                        outs: Vec::new(),
                    }
                }
            },
        }
    }

    fn alt(&mut self, branches: &[Ast]) -> Frag {
        let first_split = self.emit(Inst::Split(usize::MAX, usize::MAX));
        let mut prev_split = first_split;
        let mut outs: Vec<Patch> = Vec::new();

        for (i, branch) in branches.iter().enumerate() {
            let frag = self.node(branch);
            self.set_first(prev_split, frag.start);
            outs.extend(frag.outs);

            if i + 1 < branches.len() {
                let jmp = self.emit(Inst::Jmp(usize::MAX));
                outs.push(Patch::Target(jmp));
                let next_split = self.emit(Inst::Split(usize::MAX, usize::MAX));
                self.set_second(prev_split, self.insts.len());
                prev_split = next_split;
            } else {
                outs.push(Patch::Second(prev_split));
            }
        }

        Frag {
            start: first_split,
            outs,
        }
    }

    fn repeat(&mut self, node: &Ast, min: usize, max: Option<usize>, greedy: bool) -> Frag {
        if max == Some(0) {
            return self.empty();
        }

        // Expand counted repeats into concatenations of simpler pieces. The
        // parser caps counts at 4096 so this stays bounded.
        if min > 1 || max.is_some_and(|m| m > 1) {
            let mut parts = Vec::new();
            for _ in 0..min {
                parts.push(node.clone());
            }
            match max {
                Some(m) => {
                    for _ in min..m {
                        parts.push(Ast::Repeat {
                            node: Box::new(node.clone()),
                            min: 0,
                            max: Some(1),
                            greedy,
                        });
                    }
                }
                None => parts.push(Ast::Repeat {
                    node: Box::new(node.clone()),
                    min: 0,
                    max: None,
                    greedy,
                }),
            }
            return self.node(&Ast::Concat(parts));
        }

        match (min, max) {
            (0, Some(1)) => self.optional(node, greedy),
            (1, None) => self.plus(node, greedy),
            (0, None) => self.star(node, greedy),
            (1, Some(1)) => self.node(node),
            _ => self.empty(),
        }
    }

    fn optional(&mut self, node: &Ast, greedy: bool) -> Frag {
        let split = self.emit(Inst::Split(usize::MAX, usize::MAX));
        let body = self.node(node);
        if greedy {
            self.set_first(split, body.start);
            Frag {
                start: split,
                outs: {
                    let mut outs = vec![Patch::Second(split)];
                    outs.extend(body.outs);
                    outs
                },
            }
        } else {
            self.set_second(split, body.start);
            Frag {
                start: split,
                outs: {
                    let mut outs = vec![Patch::First(split)];
                    outs.extend(body.outs);
                    outs
                },
            }
        }
    }

    fn star(&mut self, node: &Ast, greedy: bool) -> Frag {
        let split = self.emit(Inst::Split(usize::MAX, usize::MAX));
        let body = self.node(node);
        // The split precedes the body, so falling through after the body would
        // reach the *next* construct. An explicit jump closes the loop.
        let loop_back = self.emit(Inst::Jmp(split));
        self.apply(&body.outs, loop_back);
        let outs = if greedy {
            self.set_first(split, body.start);
            vec![Patch::Second(split)]
        } else {
            self.set_second(split, body.start);
            vec![Patch::First(split)]
        };
        Frag { start: split, outs }
    }

    fn plus(&mut self, node: &Ast, greedy: bool) -> Frag {
        let body = self.node(node);
        let body_start = body.start;
        let split = self.emit(Inst::Split(usize::MAX, usize::MAX));
        let outs = if greedy {
            self.set_first(split, body_start);
            vec![Patch::Second(split)]
        } else {
            self.set_second(split, body_start);
            vec![Patch::First(split)]
        };
        self.apply(&body.outs, split);
        Frag {
            start: body_start,
            outs,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Flags;
    use crate::parser;

    fn listing(pattern: &str) -> String {
        let parsed = parser::parse(pattern, Flags::default()).unwrap();
        compile(&parsed.ast, parsed.groups, pattern).listing()
    }

    #[test]
    fn all_operands_are_resolved() {
        for pattern in ["a|b|c", "(ab)+c", "a{2,4}", "(?:x|yz)*", "^[a-z]+\\s*$"] {
            let text = listing(pattern);
            assert!(
                !text.contains("4294967295"),
                "unpatched operand in {pattern}:\n{text}"
            );
        }
    }

    #[test]
    fn emits_save_pair_for_groups() {
        let text = listing("(a)(b)");
        assert!(text.contains("save 2"));
        assert!(text.contains("save 3"));
        assert!(text.contains("save 4"));
        assert!(text.contains("match"));
    }
}
