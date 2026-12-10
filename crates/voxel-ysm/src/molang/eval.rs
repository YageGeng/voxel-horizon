//! Tree-walking evaluation with YSM 2.x semantics.

use super::Env;
use super::Value;
use super::builtin::Function;
use super::parser::{BinOp, Expr, Stmt, Target};

/// The most arguments any builtin function reads.
const MAX_ARGS: usize = 3;

/// The most passes `loop` makes.
const MAX_LOOP: f32 = 1024.;

/// Control flow leaving an expression early.
enum Escape {
    /// `return` with its value.
    Return(Value),
    /// `break`.
    Break,
    /// `continue`.
    Continue,
}

/// Runs one program against an environment.
pub(super) struct Machine<'e, 'a> {
    /// What the program reads and writes.
    env: &'e mut Env<'a>,
    /// The program's `t.*` values.
    temps: Vec<Value>,
}

impl<'e, 'a> Machine<'e, 'a> {
    /// A machine with `temps` unset temporaries.
    pub(super) fn new(env: &'e mut Env<'a>, temps: u16) -> Self {
        Self {
            env,
            temps: vec![Value::Unset; usize::from(temps)],
        }
    }

    /// The program's value: `return`'s, else the last expression statement's.
    pub(super) fn program(&mut self, body: &[Stmt]) -> Value {
        match self.statements(body) {
            Ok(value) | Err(Escape::Return(value)) => value,
            Err(Escape::Break | Escape::Continue) => Value::Unset,
        }
    }

    /// Runs `body` in order; its value is the last expression statement's.
    fn statements(&mut self, body: &[Stmt]) -> Result<Value, Escape> {
        let mut last = Value::Unset;
        for stmt in body {
            match stmt {
                Stmt::Expr(expr) => last = self.eval(expr)?,
                Stmt::Return(expr) => {
                    return Err(Escape::Return(self.eval(expr)?));
                },
                Stmt::Break => return Err(Escape::Break),
                Stmt::Continue => return Err(Escape::Continue),
            }
        }
        Ok(last)
    }

    /// The value of `expr`.
    fn eval(&mut self, expr: &Expr) -> Result<Value, Escape> {
        Ok(match expr {
            Expr::Const(value) => value.clone(),
            Expr::Var(slot) => self.env.vars.get(*slot),
            Expr::Temp(slot) => self
                .temps
                .get(usize::from(*slot))
                .cloned()
                .unwrap_or_default(),
            Expr::Builtin(builtin) => Value::Number(builtin.read(self.env)),
            Expr::Call(function, args) => self.call(*function, args)?,
            Expr::System(kind, slot, args) => {
                let [input, params @ ..] = self.args::<4>(args)?;
                Value::from(
                    self.env.vars.systems.sample(*slot, *kind, input, params),
                )
            },
            Expr::Neg(operand) => Value::from(-self.eval(operand)?.number()),
            Expr::Not(operand) => Value::from(!self.eval(operand)?.truthy()),
            Expr::Binary(op, lhs, rhs) => {
                let (lhs, rhs) = (self.eval(lhs)?, self.eval(rhs)?);
                self.binary(*op, &lhs, &rhs)
            },
            Expr::And(lhs, rhs) => Value::from(
                self.eval(lhs)?.truthy() && self.eval(rhs)?.truthy(),
            ),
            Expr::Or(lhs, rhs) => Value::from(
                self.eval(lhs)?.truthy() || self.eval(rhs)?.truthy(),
            ),
            Expr::Cond(condition, then, otherwise) => {
                if self.eval(condition)?.truthy() {
                    self.eval(then)?
                } else if let Some(otherwise) = otherwise {
                    self.eval(otherwise)?
                } else {
                    Value::Unset
                }
            },
            Expr::Coalesce(lhs, rhs) => match self.eval(lhs)? {
                Value::Unset => self.eval(rhs)?,
                value => value,
            },
            Expr::Assign(target, rhs) => {
                let value = self.eval(rhs)?;
                match *target {
                    Target::Var(slot) => self.env.vars.set(slot, value.clone()),
                    Target::Temp(slot) => {
                        if let Some(cell) =
                            self.temps.get_mut(usize::from(slot))
                        {
                            *cell = value.clone();
                        }
                    },
                }
                value
            },
            Expr::Block(body) => self.statements(body)?,
            Expr::Loop(count, body) => {
                let count =
                    self.eval(count)?.number().round().clamp(0., MAX_LOOP);
                for _ in 0..count as i32 {
                    match self.eval(body) {
                        Ok(_) | Err(Escape::Continue) => {},
                        Err(Escape::Break) => break,
                        Err(escape @ Escape::Return(_)) => return Err(escape),
                    }
                }
                Value::Unset
            },
        })
    }

    /// `args` evaluated in order as numbers. Every argument runs for its side effects; only
    /// the first `N` are kept, and missing ones read 0.
    fn args<const N: usize>(
        &mut self,
        args: &[Expr],
    ) -> Result<[f32; N], Escape> {
        let mut values = [0.; N];
        for (i, arg) in args.iter().enumerate() {
            let value = self.eval(arg)?.number();
            if let Some(slot) = values.get_mut(i) {
                *slot = value;
            }
        }
        Ok(values)
    }

    /// Calls `function` with `args` evaluated in order; no function reads past the third.
    fn call(
        &mut self,
        function: Function,
        args: &[Expr],
    ) -> Result<Value, Escape> {
        let values = self.args::<MAX_ARGS>(args)?;
        Ok(match function {
            Function::Math(math) => {
                Value::from(math.apply(&values, self.env.rng))
            },
            Function::Passthrough => {
                Value::from(values.get(1).copied().unwrap_or(0.))
            },
            Function::Inert => Value::Number(0.),
        })
    }

    /// `lhs op rhs`. Strings compare as text; everything else as numbers.
    #[expect(clippy::float_cmp, reason = "Molang compares numbers exactly")]
    fn binary(&self, op: BinOp, lhs: &Value, rhs: &Value) -> Value {
        if let (Value::Text(a), Value::Text(b)) = (lhs, rhs) {
            match op {
                BinOp::Eq => return Value::from(a == b),
                BinOp::Ne => return Value::from(a != b),
                _ => {},
            }
        }
        let (a, b) = (lhs.number(), rhs.number());
        match op {
            BinOp::Add => Value::from(a + b),
            BinOp::Sub => Value::from(a - b),
            BinOp::Mul => Value::from(a * b),
            // YSM 2.x models divide by zero to 0.
            BinOp::Div if b == 0. && self.env.legacy_division => {
                Value::Number(0.)
            },
            BinOp::Div => Value::from(a / b),
            BinOp::Eq => Value::from(a == b),
            BinOp::Ne => Value::from(a != b),
            BinOp::Lt => Value::from(a < b),
            BinOp::Le => Value::from(a <= b),
            BinOp::Gt => Value::from(a > b),
            BinOp::Ge => Value::from(a >= b),
        }
    }
}
