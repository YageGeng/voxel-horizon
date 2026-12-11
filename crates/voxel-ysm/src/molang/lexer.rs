//! Splits Molang source into tokens.

use std::sync::Arc;

use super::MolangError;

/// One token and the byte offset it starts at.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Token {
    /// What was read.
    pub kind: Kind,
    /// Byte offset in the source.
    pub at: usize,
}

/// Token kinds.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Kind {
    /// A number literal.
    Number(f32),
    /// A single-quoted string.
    Text(Arc<str>),
    /// A name, lowercased, with its dotted parts (`math.abs`, `v.a.b`).
    Name(String),
    /// Punctuation or an operator, spelled as in the source.
    Symbol(&'static str),
    /// The end of the source.
    End,
}

/// Operators and punctuation, longest first so `??` wins over `?`. A `.` reaches this list
/// only outside numbers (`.5`) and names (`v.a.b`): a member, as in `ysm.bone_rot('a').x`.
const SYMBOLS: [&str; 27] = [
    "??", "==", "!=", "<=", ">=", "&&", "||", "->", "(", ")", "{", "}", "[",
    "]", ",", ";", "?", ":", "=", "<", ">", "!", "+", "-", "*", "/", ".",
];

impl Token {
    /// Reads every token of `src`, ending with [`Kind::End`].
    pub(super) fn tokenize(src: &str) -> Result<Vec<Self>, MolangError> {
        let bytes = src.as_bytes();
        let mut tokens = Vec::new();
        let mut at = 0;
        while let Some(&byte) = bytes.get(at) {
            let rest = src.get(at..).unwrap_or_default();
            if byte.is_ascii_whitespace() {
                at += 1;
            } else if rest.starts_with("//") {
                // Comments run to the end of the line.
                at += rest.find('\n').unwrap_or(rest.len());
            } else if byte.is_ascii_digit()
                || (byte == b'.'
                    && bytes.get(at + 1).is_some_and(u8::is_ascii_digit))
            {
                let len = rest
                    .find(|c: char| !(c.is_ascii_digit() || c == '.'))
                    .unwrap_or(rest.len());
                let text = rest.get(..len).unwrap_or_default();
                let value =
                    text.parse().map_err(|_invalid| MolangError::Lex { at })?;
                tokens.push(Token {
                    kind: Kind::Number(value),
                    at,
                });
                // A trailing `f` marks a float literal in some authored files.
                at += len
                    + usize::from(matches!(
                        bytes.get(at + len),
                        Some(b'f' | b'F')
                    ));
            } else if byte.is_ascii_alphabetic() || byte == b'_' {
                let len = rest
                    .find(|c: char| {
                        !(c.is_ascii_alphanumeric() || c == '_' || c == '.')
                    })
                    .unwrap_or(rest.len());
                let name =
                    rest.get(..len).unwrap_or_default().to_ascii_lowercase();
                tokens.push(Token {
                    kind: Kind::Name(name),
                    at,
                });
                at += len;
            } else if byte == b'\'' {
                let body = rest.get(1..).unwrap_or_default();
                let end = body.find('\'').ok_or(MolangError::Lex { at })?;
                tokens.push(Token {
                    kind: Kind::Text(
                        body.get(..end).unwrap_or_default().into(),
                    ),
                    at,
                });
                at += end + 2;
            } else if let Some(symbol) =
                SYMBOLS.iter().find(|symbol| rest.starts_with(**symbol))
            {
                tokens.push(Token {
                    kind: Kind::Symbol(symbol),
                    at,
                });
                at += symbol.len();
            } else {
                return Err(MolangError::Lex { at });
            }
        }
        tokens.push(Token {
            kind: Kind::End,
            at,
        });
        Ok(tokens)
    }
}
