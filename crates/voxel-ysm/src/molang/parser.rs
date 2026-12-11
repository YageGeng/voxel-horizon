//! Pratt parser from tokens to the resolved expression tree.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use typed_builder::TypedBuilder;

use super::builtin::{Builtin, Function};
use super::lexer::{Kind, Token};
use super::system::SystemKind;
use super::{MolangError, Value, VariableLayout};
use crate::controller::HandInput;
use crate::geometry::Skeleton;

/// A statement.
#[derive(Clone, Debug)]
pub(super) enum Stmt {
    /// Anonymous playback authored in a Bedrock sound key or state.
    Sound(Arc<str>),
    /// An expression; the last one's value is the program's.
    Expr(Expr),
    /// `return <expr>`.
    Return(Expr),
    /// `break` out of the innermost loop.
    Break,
    /// `continue` with the innermost loop's next pass.
    Continue,
}

/// A binary operator that evaluates both sides.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// Where an assignment stores.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Target {
    /// An entity variable slot.
    Var(u16),
    /// A wearer-wide entity variable shared by body and arm programs.
    Roaming(u16),
    /// A temporary slot of this program.
    Temp(u16),
}

/// An expression with every name resolved.
#[derive(Clone, Debug)]
pub(super) enum Expr {
    Const(Value),
    Read(Target),
    Builtin(Builtin),
    Call(Function, Vec<Expr>),
    /// Component 0, 1 or 2 (`.x`, `.y`, `.z`) of a vector; anything else gives unset.
    Member(Box<Expr>, usize),
    /// A bone query on bone number `Some(n)` of the model, or on a bone it lacks.
    Bone(BoneQuery, Option<u16>),
    /// A controller action, with its arguments (the name literal first for
    /// `ctrl.set_animation`).
    Action(Action, Vec<Expr>),
    /// `ctrl.hold`, `ctrl.use` or `ctrl.swing` on what a hand holds.
    HandTest(HandTest),
    Neg(Box<Expr>),
    Not(Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    /// Short-circuit `&&`.
    And(Box<Expr>, Box<Expr>),
    /// Short-circuit `||`.
    Or(Box<Expr>, Box<Expr>),
    /// `c ? a : b`; without `: b` a false condition gives unset.
    Cond(Box<Expr>, Box<Expr>, Option<Box<Expr>>),
    /// `a ?? b`: `b` only when `a` is unset.
    Coalesce(Box<Expr>, Box<Expr>),
    Assign(Target, Box<Expr>),
    /// `{ ... }`: its statements' value.
    Block(Vec<Stmt>),
    /// `loop(count, body)`.
    Loop(Box<Expr>, Box<Expr>),
    /// A physics system by slot, with its arguments after the name.
    System(SystemKind, u16, Vec<Expr>),
}

impl Stmt {
    /// Adds the entity variable slots this statement may assign to `out`.
    pub(super) fn assigned(&self, out: &mut BTreeSet<u16>) {
        match self {
            Self::Expr(expr) | Self::Return(expr) => expr.assigned(out),
            Self::Sound(_) | Self::Break | Self::Continue => {},
        }
    }
}

impl Expr {
    /// Adds the entity variable slots this expression may assign to `out`.
    fn assigned(&self, out: &mut BTreeSet<u16>) {
        match self {
            Self::Assign(target, value) => {
                if let Target::Var(slot) | Target::Roaming(slot) = target {
                    out.insert(*slot);
                }
                value.assigned(out);
            },
            Self::Const(_)
            | Self::Read(_)
            | Self::Builtin(_)
            | Self::Bone(..)
            | Self::HandTest(_) => {},
            Self::Action(_, args) => {
                args.iter().for_each(|arg| arg.assigned(out));
            },
            Self::Member(inner, _) => inner.assigned(out),
            Self::Call(_, args) | Self::System(_, _, args) => {
                args.iter().for_each(|arg| arg.assigned(out));
            },
            Self::Neg(inner) | Self::Not(inner) => inner.assigned(out),
            Self::Binary(_, a, b)
            | Self::And(a, b)
            | Self::Or(a, b)
            | Self::Coalesce(a, b)
            | Self::Loop(a, b) => {
                a.assigned(out);
                b.assigned(out);
            },
            Self::Cond(c, a, b) => {
                c.assigned(out);
                a.assigned(out);
                if let Some(b) = b {
                    b.assigned(out);
                }
            },
            Self::Block(body) => {
                body.iter().for_each(|stmt| stmt.assigned(out))
            },
        }
    }
}

/// Binding power of prefix operators.
const PREFIX_BP: u8 = 10;

/// Parses one program, resolving names as it goes.
#[derive(TypedBuilder)]
pub(super) struct Parser<'a> {
    /// The tokens, ending with [`Kind::End`].
    tokens: Vec<Token>,
    /// The next token.
    pos: usize,
    /// Entity variable slots.
    layout: &'a mut VariableLayout,
    /// Builtin names nothing answers.
    unknown: &'a mut BTreeSet<String>,
    /// This program's `t.*` slots.
    #[builder(default)]
    temps: HashMap<String, u16>,
    /// The model's skeleton, which `ysm.bone_*` names resolve against.
    #[builder(default)]
    skeleton: Option<&'a Skeleton>,
}

/// What a controller action does.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Action {
    /// `ctrl.set_animation(name[, mode])`.
    SetAnimation(Arc<str>),
    /// `ctrl.indicate_reload()`.
    IndicateReload,
    /// `ctrl.reset()`.
    Reset,
    /// `ctrl.set_beginning_transition_length(seconds)`.
    Transition,
}

/// A test of what a hand holds: `ctrl.hold`, `ctrl.use` or `ctrl.swing`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct HandTest {
    /// Which test.
    pub verb: Verb,
    /// Whether it tests the off hand rather than the main one.
    pub off: bool,
    /// What the item must be.
    pub filter: Filter,
}

/// What a hand test asks of the hand besides its item.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Verb {
    /// Holds it.
    Hold,
    /// Uses it.
    Use,
    /// Swings it.
    Swing,
}

/// The item a hand test matches.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Filter {
    /// `$id`: this item.
    Item(String),
    /// `:category` (or a bare name): an item of this animation category.
    Category(String),
    /// `empty`: nothing.
    Empty,
    /// `#tag`: never, as this game has no item tags.
    Never,
}

impl HandTest {
    /// Whether `hand` passes the test.
    pub(super) fn passes(&self, hand: &HandInput) -> bool {
        let doing = match self.verb {
            Verb::Hold => true,
            Verb::Use => hand.using,
            Verb::Swing => hand.stroke.is_some(),
        };
        doing
            && match &self.filter {
                Filter::Item(item) => {
                    hand.item.as_deref() == Some(item.as_str())
                },
                Filter::Category(category) => {
                    hand.category.as_deref() == Some(category.as_str())
                },
                Filter::Empty => hand.item.is_none(),
                Filter::Never => false,
            }
    }
}

/// What a `ysm.bone_*` call reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum BoneQuery {
    /// `ysm.bone_rot`: rest plus animated rotation, in degrees.
    Rotation,
    /// `ysm.bone_pos`: the animated position offset, in pixels.
    Position,
    /// `ysm.bone_scale`: the animated scale.
    Scale,
}

impl<'a> Parser<'a> {
    /// A parser over `tokens`.
    pub(super) fn new(
        tokens: Vec<Token>,
        layout: &'a mut VariableLayout,
        unknown: &'a mut BTreeSet<String>,
        skeleton: Option<&'a Skeleton>,
    ) -> Self {
        Self::builder()
            .tokens(tokens)
            .pos(0)
            .layout(layout)
            .unknown(unknown)
            .skeleton(skeleton)
            .build()
    }

    /// The whole program and how many temporaries it uses.
    pub(super) fn program(mut self) -> Result<(Vec<Stmt>, u16), MolangError> {
        let body = self.statements(None)?;
        let temps = u16::try_from(self.temps.len()).unwrap_or(u16::MAX);
        Ok((body, temps))
    }

    /// The next token's kind.
    fn peek(&self) -> &Kind {
        self.tokens.get(self.pos).map_or(&Kind::End, |t| &t.kind)
    }

    /// The next token's byte offset.
    fn at(&self) -> usize {
        self.tokens.get(self.pos).map_or(0, |t| t.at)
    }

    /// Whether the next token is `symbol`.
    fn is(&self, symbol: &str) -> bool {
        matches!(self.peek(), Kind::Symbol(s) if *s == symbol)
    }

    /// Consumes `symbol` if it is next.
    fn eat(&mut self, symbol: &str) -> bool {
        let found = self.is(symbol);
        self.pos += usize::from(found);
        found
    }

    /// Consumes `symbol` or fails.
    fn expect(
        &mut self,
        symbol: &'static str,
        expected: &'static str,
    ) -> Result<(), MolangError> {
        if self.eat(symbol) {
            Ok(())
        } else {
            Err(self.error(expected))
        }
    }

    /// A parse error at the next token.
    fn error(&self, expected: &'static str) -> MolangError {
        MolangError::Parse {
            at: self.at(),
            expected,
        }
    }

    /// Statements up to `close` (`}`) or the end, separated by `;`; empty statements are
    /// allowed.
    fn statements(
        &mut self,
        close: Option<&'static str>,
    ) -> Result<Vec<Stmt>, MolangError> {
        let mut body = Vec::new();
        loop {
            // Empty statements and YSM's `:;` section markers do nothing.
            while self.eat(";") || (self.is(":") && self.next_is(";")) {
                self.eat(":");
            }
            let closed = match close {
                Some(close) => self.is(close),
                None => *self.peek() == Kind::End,
            };
            if closed {
                return Ok(body);
            }
            body.push(self.statement()?);
            let closed = match close {
                Some(close) => self.is(close),
                None => *self.peek() == Kind::End,
            };
            if !closed {
                self.expect(";", "`;`")?;
            }
        }
    }

    /// Whether the token after the next is `symbol`.
    fn next_is(&self, symbol: &str) -> bool {
        matches!(
            self.tokens.get(self.pos + 1).map(|t| &t.kind),
            Some(Kind::Symbol(s)) if *s == symbol
        )
    }

    /// One statement.
    fn statement(&mut self) -> Result<Stmt, MolangError> {
        if let Kind::Name(name) = self.peek() {
            match name.as_str() {
                "return" => {
                    self.pos += 1;
                    return Ok(Stmt::Return(self.expr(0)?));
                },
                "break" => {
                    self.pos += 1;
                    return Ok(Stmt::Break);
                },
                "continue" => {
                    self.pos += 1;
                    return Ok(Stmt::Continue);
                },
                _ => {},
            }
        }
        Ok(Stmt::Expr(self.expr(0)?))
    }

    /// An expression whose operators bind at least as tightly as `min_bp`.
    fn expr(&mut self, min_bp: u8) -> Result<Expr, MolangError> {
        let mut lhs = self.prefix()?;
        while let Kind::Symbol(op) = *self.peek() {
            // (left binding power, right binding power) of each infix operator.
            let (l_bp, r_bp) = match op {
                "=" => (1, 1),
                "??" => (2, 3),
                "?" => (3, 3),
                "||" => (4, 5),
                "&&" => (5, 6),
                "==" | "!=" => (6, 7),
                "<" | "<=" | ">" | ">=" => (7, 8),
                "+" | "-" => (8, 9),
                "*" | "/" => (9, 10),
                "->" => (11, 12),
                "[" => (12, 0),
                "." => (13, 0),
                _ => break,
            };
            if l_bp < min_bp {
                break;
            }
            self.pos += 1;
            lhs = match op {
                "=" => {
                    let rhs = self.expr(r_bp)?;
                    match lhs {
                        Expr::Read(target) => {
                            Expr::Assign(target, Box::new(rhs))
                        },
                        // Writes to names this runtime ignores still run their right side.
                        _ => rhs,
                    }
                },
                "?" => {
                    let then = self.expr(1)?;
                    let otherwise = if self.eat(":") {
                        Some(Box::new(self.expr(r_bp)?))
                    } else {
                        None
                    };
                    Expr::Cond(Box::new(lhs), Box::new(then), otherwise)
                },
                "??" => {
                    Expr::Coalesce(Box::new(lhs), Box::new(self.expr(r_bp)?))
                },
                "&&" => Expr::And(Box::new(lhs), Box::new(self.expr(r_bp)?)),
                "||" => Expr::Or(Box::new(lhs), Box::new(self.expr(r_bp)?)),
                // Single player: there is no other entity to point at.
                "->" => {
                    self.expr(r_bp)?;
                    Expr::Const(Value::Unset)
                },
                "." => {
                    let Kind::Name(member) = self.peek().clone() else {
                        return Err(self.error("a member name"));
                    };
                    self.pos += 1;
                    match ["x", "y", "z"]
                        .iter()
                        .position(|axis| *axis == member)
                    {
                        Some(axis) => Expr::Member(Box::new(lhs), axis),
                        None => Expr::Const(Value::Unset),
                    }
                },
                // Arrays are not supported: indexing reads unset.
                "[" => {
                    self.expr(0)?;
                    self.expect("]", "`]`")?;
                    Expr::Const(Value::Unset)
                },
                _ => {
                    let op = match op {
                        "+" => BinOp::Add,
                        "-" => BinOp::Sub,
                        "*" => BinOp::Mul,
                        "/" => BinOp::Div,
                        "==" => BinOp::Eq,
                        "!=" => BinOp::Ne,
                        "<" => BinOp::Lt,
                        "<=" => BinOp::Le,
                        ">" => BinOp::Gt,
                        _ => BinOp::Ge,
                    };
                    let rhs = self.expr(r_bp)?;
                    Expr::Binary(op, Box::new(lhs), Box::new(rhs))
                },
            };
        }
        Ok(lhs)
    }

    /// A literal, name, call, group, block or prefix operation.
    fn prefix(&mut self) -> Result<Expr, MolangError> {
        let token = self.peek().clone();
        self.pos += 1;
        match token {
            Kind::Number(n) => Ok(Expr::Const(Value::Number(n))),
            Kind::Text(text) => Ok(Expr::Const(Value::Text(text))),
            Kind::Name(name) => self.name(name),
            Kind::Symbol("(") => {
                let inner = self.expr(0)?;
                self.expect(")", "`)`")?;
                Ok(inner)
            },
            Kind::Symbol("{") => {
                let body = self.statements(Some("}"))?;
                self.expect("}", "`}`")?;
                Ok(Expr::Block(body))
            },
            Kind::Symbol("-") => Ok(match self.expr(PREFIX_BP)? {
                // Folding keeps negative literals constant.
                Expr::Const(Value::Number(n)) => Expr::Const(Value::Number(-n)),
                operand => Expr::Neg(Box::new(operand)),
            }),
            Kind::Symbol("+") => self.expr(PREFIX_BP),
            Kind::Symbol("!") => Ok(Expr::Not(Box::new(self.expr(PREFIX_BP)?))),
            _ => {
                self.pos -= 1;
                Err(self.error("an expression"))
            },
        }
    }

    /// Call arguments after the opening `(`, through the closing `)`.
    fn arguments(&mut self) -> Result<Vec<Expr>, MolangError> {
        let mut args = Vec::new();
        if self.eat(")") {
            return Ok(args);
        }
        loop {
            args.push(self.expr(0)?);
            if self.eat(")") {
                return Ok(args);
            }
            self.expect(",", "`,` or `)`")?;
        }
    }

    /// The controller name `ctrl.<name>` with call arguments `args`: an action, a hand
    /// test, a constant, or 0 for other mods' tests; `None` for main states and the rest.
    fn controller(
        &mut self,
        name: &str,
        args: &mut Option<Vec<Expr>>,
    ) -> Option<Expr> {
        let number = |n: f32| Some(Expr::Const(Value::Number(n)));
        let action = match name {
            "set_animation" => {
                let Some(Expr::Const(Value::Text(animation))) =
                    args.as_ref().and_then(|args| args.first())
                else {
                    self.unknown.insert(format!("ctrl.{name}"));
                    return number(0.);
                };
                Action::SetAnimation(Arc::clone(animation))
            },
            "indicate_reload" => Action::IndicateReload,
            "reset" => Action::Reset,
            "set_beginning_transition_length" => Action::Transition,
            "hold" | "use" | "swing" => {
                return Some(Self::hand_test(name, args.as_deref()));
            },
            "state_continue" => return number(2.),
            "state_stop" => return number(3.),
            "state_pause" => return number(4.),
            "state_bypass" => return number(5.),
            "loop" => return number(10.),
            "play_once" => return number(11.),
            "hold_on_last_frame" => return number(12.),
            // No armour, and none of these mods, in this game.
            "armor"
            | "tac_hold_gun"
            | "parcool_state"
            | "carryon_is_princess"
            | "slashblade_animation"
            | "bcombat_attack_animation" => return number(0.),
            _ => return None,
        };
        Some(Expr::Action(action, args.take().unwrap_or_default()))
    }

    /// `ctrl.<verb>(hand, filter)` with literal arguments; 0 otherwise.
    fn hand_test(verb: &str, args: Option<&[Expr]>) -> Expr {
        let verb = match verb {
            "use" => Verb::Use,
            "swing" => Verb::Swing,
            _ => Verb::Hold,
        };
        let Some(
            [
                Expr::Const(Value::Text(hand)),
                Expr::Const(Value::Text(filter)),
            ],
        ) = args
        else {
            return Expr::Const(Value::Number(0.));
        };
        let off = match hand.to_ascii_lowercase().as_str() {
            "mainhand" => false,
            "offhand" => true,
            _ => return Expr::Const(Value::Number(0.)),
        };
        let filter = if let Some(item) = filter.strip_prefix('$') {
            Filter::Item(item.to_owned())
        } else if let Some(category) = filter.strip_prefix(':') {
            Filter::Category(category.to_owned())
        } else if filter.starts_with('#') {
            Filter::Never
        } else if &**filter == "empty" {
            Filter::Empty
        } else {
            Filter::Category(filter.to_string())
        };
        Expr::HandTest(HandTest { verb, off, filter })
    }

    /// Resolves `name`, with its call arguments if a `(` follows.
    fn name(&mut self, name: String) -> Result<Expr, MolangError> {
        // Long scope prefixes shortened: `query.` → `q.`, `variable.` → `v.`, `temp.` →
        // `t.`, `context.` → `c.`, and `r.` → `v.roaming.`.
        const SCOPES: [(&str, &str); 5] = [
            ("query.", "q."),
            ("variable.", "v."),
            ("temp.", "t."),
            ("context.", "c."),
            ("r.", "v.roaming."),
        ];
        let name = SCOPES
            .iter()
            .find_map(|(long, short)| {
                name.strip_prefix(long).map(|rest| format!("{short}{rest}"))
            })
            .unwrap_or(name);
        let mut args = if self.eat("(") {
            Some(self.arguments()?)
        } else {
            None
        };
        let unset = Ok(Expr::Const(Value::Unset));
        match name.as_str() {
            "true" => return Ok(Expr::Const(Value::Number(1.))),
            "false" => return Ok(Expr::Const(Value::Number(0.))),
            "null" => return unset,
            "math.pi" => {
                return Ok(Expr::Const(Value::Number(std::f32::consts::PI)));
            },
            "math.e" => {
                return Ok(Expr::Const(Value::Number(std::f32::consts::E)));
            },
            "loop" => {
                let mut args = args.unwrap_or_default().into_iter();
                let (Some(count), Some(body)) = (args.next(), args.next())
                else {
                    return Err(self.error("`loop(count, body)`"));
                };
                return Ok(Expr::Loop(Box::new(count), Box::new(body)));
            },
            // Without arrays there is nothing to iterate.
            "for_each" => return unset,
            _ => {},
        }
        if let Some(ctrl) = name.strip_prefix("ctrl.")
            && let Some(expr) = self.controller(ctrl, &mut args)
        {
            return Ok(expr);
        }
        if name.starts_with("v.") {
            let slot = self.layout.slot(&name);
            return Ok(Expr::Read(if name.starts_with("v.roaming.") {
                Target::Roaming(slot)
            } else {
                Target::Var(slot)
            }));
        }
        if name.starts_with("t.") {
            let next = u16::try_from(self.temps.len()).unwrap_or(u16::MAX);
            return Ok(Expr::Read(Target::Temp(
                *self.temps.entry(name).or_insert(next),
            )));
        }
        // Context queries and user functions come with later sub-projects.
        if name.starts_with("c.") || name.starts_with("fn.") {
            return unset;
        }
        if let Some(query) = match name.as_str() {
            "ysm.bone_rot" => Some(BoneQuery::Rotation),
            "ysm.bone_pos" => Some(BoneQuery::Position),
            "ysm.bone_scale" => Some(BoneQuery::Scale),
            _ => None,
        } {
            // Resolved now, so a frame reads the pose by index.
            let index = match args.as_deref() {
                Some([Expr::Const(Value::Text(bone))]) => {
                    self.skeleton.and_then(|skeleton| skeleton.find(bone))
                },
                _ => None,
            };
            return Ok(Expr::Bone(query, index));
        }
        let kind = match name.as_str() {
            "ysm.first_order" => Some(SystemKind::First),
            "ysm.second_order" => Some(SystemKind::Second),
            _ => None,
        };
        // A system named by a string literal gets its own state, shared by every call alike
        // in kind, name and arguments: a repeated expression advances once per frame, while
        // calls that reuse a name for another input (mirrored hair) follow their own. Any
        // other name passes its input through.
        if let (
            Some(kind),
            Some([Expr::Const(Value::Text(system)), rest @ ..]),
        ) = (kind, args.as_deref())
        {
            let slot =
                self.layout.system(&format!("{kind:?} {system} {rest:?}"));
            return Ok(Expr::System(kind, slot, rest.to_vec()));
        }
        if args.is_none() && name == "ysm.stop_all_sounds" {
            return Ok(Expr::Call(Function::StopAllSounds, Vec::new()));
        }
        if let Some(args) = args
            && let Some(function) = Function::resolve(&name)
        {
            return Ok(Expr::Call(function, args));
        }
        if let Some(builtin) = Builtin::resolve(&name) {
            return Ok(Expr::Builtin(builtin));
        }
        // A bare word such as `o` reads 0, as in YSM; dotted names are unknown builtins.
        if name.contains('.') {
            self.unknown.insert(name);
        }
        Ok(Expr::Const(Value::Number(0.)))
    }
}
