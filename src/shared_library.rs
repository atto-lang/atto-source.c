//! Static namespace views of the pinned, allocation-free library sources.
//! The shared frontend resolves calls, visibility and types after linking.
use atto_compiler::lexer::{self, Tok, Token};
use atto_compiler::{Diagnostic, Pos, SOURCE_CAP};
use std::borrow::Cow;
use std::collections::BTreeSet;

struct Unit {
    selector: &'static str,
    source: &'static str,
    module: Option<&'static str>,
}

const UNITS: &[Unit] = &[
    Unit {
        selector: "core.borrow_ranges",
        source: include_str!("../library/core/borrow_ranges.atto"),
        module: None,
    },
    Unit {
        selector: "core.byte_bounds",
        source: include_str!("../library/core/byte_bounds.atto"),
        module: None,
    },
    Unit {
        selector: "core.byte_budget",
        source: include_str!("../library/core/byte_budget.atto"),
        module: None,
    },
    Unit {
        selector: "core.cell",
        source: include_str!("../library/core/cell.atto"),
        module: Some("cell"),
    },
    Unit {
        selector: "core.hash",
        source: include_str!("../library/core/hash.atto"),
        module: Some("hash"),
    },
    Unit {
        selector: "core.identity",
        source: include_str!("../library/core/identity.atto"),
        module: None,
    },
    Unit {
        selector: "core.math",
        source: include_str!("../library/core/math.atto"),
        module: Some("math"),
    },
    Unit {
        selector: "core.perf_ids",
        source: include_str!("../library/core/perf_ids.atto"),
        module: Some("PerfIds"),
    },
    Unit {
        selector: "core.size_math",
        source: include_str!("../library/core/size_math.atto"),
        module: None,
    },
    Unit {
        selector: "core.unicode",
        source: include_str!("../library/core/unicode.atto"),
        module: None,
    },
    Unit {
        selector: "alloc.bounds",
        source: include_str!("../library/alloc/bounds.atto"),
        module: Some("bounds"),
    },
    Unit {
        selector: "alloc.dense_index",
        source: include_str!("../library/alloc/dense_index.atto"),
        module: Some("dense_index"),
    },
    Unit {
        selector: "alloc.layout_policy",
        source: include_str!("../library/alloc/layout_policy.atto"),
        module: Some("layout_policy"),
    },
    Unit {
        selector: "alloc.arena_lifecycle",
        source: include_str!("../library/alloc/policy/arena_lifecycle.atto"),
        module: None,
    },
    Unit {
        selector: "std.fs_api_policy",
        source: include_str!("../library/std/fs_api_policy.atto"),
        module: None,
    },
    Unit {
        selector: "std.fs_io_policy",
        source: include_str!("../library/std/fs_io_policy.atto"),
        module: None,
    },
    Unit {
        selector: "std.fs_text_policy",
        source: include_str!("../library/std/fs_text_policy.atto"),
        module: None,
    },
    Unit {
        selector: "std.http_response_policy",
        source: include_str!("../library/std/http_response_policy.atto"),
        module: None,
    },
];

fn import_error(pos: Pos, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(pos, "E_C_IMPORT", message)
}

/// Lexer positions count Unicode scalar values and treat CRLF as one break.
fn offset(source: &str, position: Pos) -> Option<usize> {
    let mut line = 1;
    let mut col = 1;
    let mut previous_cr = false;
    for (offset, ch) in source.char_indices() {
        if line == position.line && col == position.col && !(previous_cr && ch == '\n') {
            return Some(offset);
        }
        match ch {
            '\r' => {
                line += 1;
                col = 1;
            }
            '\n' if previous_cr => {}
            '\n' => {
                line += 1;
                col = 1;
            }
            _ => col += 1,
        }
        previous_cr = ch == '\r';
    }
    (line == position.line && col == position.col).then_some(source.len())
}

struct Header<'a> {
    tokens: &'a [Token],
    at: usize,
}

impl<'a> Header<'a> {
    fn current(&self) -> &'a Token {
        &self.tokens[self.at]
    }

    fn take(&mut self, expected: &Tok) -> bool {
        if &self.current().tok == expected {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn word(&mut self, expected: &str) -> bool {
        if matches!(&self.current().tok, Tok::Ident(word) if word == expected) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn ident(&mut self) -> Result<&'a str, Diagnostic> {
        let token = self.current();
        let Tok::Ident(name) = &token.tok else {
            return Err(import_error(token.pos, "expected a namespace identifier"));
        };
        // The shared module resolver handles reserved words and the same
        // 64-byte identifier limit. Exclude synthetic lexer identifiers.
        if name.len() > 64
            || !name.starts_with(|ch: char| ch.is_alphabetic() || ch == '_' || ch == '〇')
            || !name
                .chars()
                .all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '〇')
        {
            return Err(import_error(token.pos, "invalid namespace identifier"));
        }
        self.at += 1;
        Ok(name)
    }

    fn selector(&mut self) -> Result<String, Diagnostic> {
        if let Tok::Str(value) = &self.current().tok {
            self.at += 1;
            return Ok(value.clone());
        }
        let layer = self.ident()?;
        if !self.take(&Tok::Dot) {
            return Err(import_error(
                self.current().pos,
                "expected a builtin layer.unit selector",
            ));
        }
        Ok(format!("{layer}.{}", self.ident()?))
    }
}

fn append_namespace(
    linked: &mut String,
    unit: &Unit,
    binding: &str,
    pos: Pos,
) -> Result<(), Diagnostic> {
    linked.push('\n');
    if let Some(declared) = unit.module {
        // The registry exposes this unit's public members as its namespace
        // view. Rebind only its declaration header, never the function bodies.
        let tokens = lexer::lex(unit.source)?;
        let [define, module, name, open, ..] = tokens.as_slice() else {
            return Err(import_error(pos, "invalid registered module source"));
        };
        if !matches!(&define.tok, Tok::Ident(word) if word == "define")
            || !matches!(&module.tok, Tok::Ident(word) if word == "module")
            || !matches!(&name.tok, Tok::Ident(word) if word == declared)
            || !matches!(&open.tok, Tok::Ident(word) if word == "as")
        {
            return Err(import_error(pos, "registered module declaration changed"));
        }
        // Current module bodies use unqualified sibling calls. Require that
        // property on aliasing so a future pin cannot silently change scope.
        if binding != declared
            && tokens.windows(2).any(|pair| {
                matches!(&pair[0].tok, Tok::Ident(word) if word == declared)
                    && pair[1].tok == Tok::Dot
            })
        {
            return Err(import_error(
                pos,
                "this module requires its declared namespace name",
            ));
        }
        let start = offset(unit.source, name.pos)
            .ok_or_else(|| import_error(pos, "invalid module source position"))?;
        linked.push_str(&unit.source[..start]);
        linked.push_str(binding);
        linked.push_str(&unit.source[start + declared.len()..]);
    } else {
        // File-scope public functions become the namespace's public members;
        // private helpers remain confined to the same module.
        linked.push_str("define module ");
        linked.push_str(binding);
        linked.push_str(" as\n");
        linked.push_str(unit.source);
        linked.push_str("\nend\n");
    }
    Ok(())
}

/// Admit a prefix of single namespace from-imports. No path resolution or
/// runtime provider is involved. The rewritten source keeps user line and
/// column positions, then appends registered modules for normal checking.
pub(crate) fn link(source: &str) -> Result<Cow<'_, str>, Diagnostic> {
    if source.len() > SOURCE_CAP || !source.contains("import") {
        return Ok(Cow::Borrowed(source));
    }
    // Leave other frontend profiles and their lexical diagnostics to the
    // original compiler if this source isn't a recognized import prefix.
    let Ok(tokens) = lexer::lex(source) else {
        return Ok(Cow::Borrowed(source));
    };
    let mut header = Header {
        tokens: &tokens,
        at: 0,
    };
    let mut imports = Vec::new();
    let mut bindings = BTreeSet::new();
    let mut units = BTreeSet::new();
    let mut consumed = 0;
    while matches!(&header.current().tok, Tok::Ident(word) if word == "import") {
        let pos = header.current().pos;
        header.at += 1;
        if !header.word("namespace") {
            header.word("ns");
        }
        let name = header.ident()?;
        let binding = if header.word("as") {
            header.ident()?
        } else {
            name
        };
        if !header.word("from") {
            return Err(import_error(pos, "expected a single namespace from-import"));
        }
        let selector = header.selector()?;
        let unit = UNITS
            .iter()
            .find(|unit| unit.selector == selector)
            .ok_or_else(|| import_error(pos, format!("unregistered builtin unit '{selector}'")))?;
        if unit.selector.rsplit_once('.').map(|(_, unit)| unit) != Some(name) {
            return Err(import_error(
                pos,
                "namespace selector must match the registered unit name",
            ));
        }
        if !bindings.insert(binding) || !units.insert(unit.selector) {
            return Err(import_error(
                pos,
                "duplicate namespace binding or unit import",
            ));
        }
        let semi = header.current().pos;
        if !header.take(&Tok::Semi) {
            return Err(import_error(semi, "expected ';' after import"));
        }
        consumed = offset(source, semi)
            .ok_or_else(|| import_error(semi, "invalid import source position"))?
            + 1;
        imports.push((unit, binding, pos));
    }
    if imports.is_empty() {
        return Ok(Cow::Borrowed(source));
    }
    let mut linked = String::with_capacity(source.len());
    linked.extend(source[..consumed].chars().map(|ch| match ch {
        '\r' | '\n' => ch,
        _ => ' ',
    }));
    linked.push_str(&source[consumed..]);
    for (unit, binding, pos) in imports {
        append_namespace(&mut linked, unit, binding, pos)?;
    }
    // The normal frontend enforces the aggregate source and token caps.
    Ok(Cow::Owned(linked))
}
