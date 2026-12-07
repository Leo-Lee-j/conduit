//! Bounded, non-executing recognition of literal Python write targets.
//! Dynamic paths, branches and loops are not evaluated.
use super::{MAX_PATH_BYTES, MAX_PATH_VARIABLES, MAX_TOKENS};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Target {
    Literal(String),
    Parameter(usize),
}
#[derive(Clone, Debug, PartialEq)]
enum Token {
    Word(String),
    Literal(String),
    Symbol(char),
    Unknown,
}
impl Token {
    fn word(&self, value: &str) -> bool {
        matches!(self, Self::Word(s) if s == value)
    }
    fn symbol(&self, value: char) -> bool {
        *self == Self::Symbol(value)
    }
}
struct Statement {
    indent: usize,
    tokens: Vec<Token>,
}

pub(super) fn paths(source: &str) -> Vec<String> {
    let Some(statements) = tokenize(source) else {
        return vec![];
    };
    // An unrelated function named Path is not pathlib.Path.
    if !statements.iter().any(|s| s.indent == 0 &&
        matches!(&s.tokens[..], [a,b,c,d] if a.word("from") && b.word("pathlib") && c.word("import") && d.word("Path"))) { return vec![]; }
    // Namespace replacement and cwd changes cannot be statically resolved.
    if statements.iter().any(|s| {
        s.tokens.windows(2).any(|p| p[0].word("chdir") && p[1].symbol('('))
            || matches!(&s.tokens[..], [Token::Word(name), eq, ..] if name == "Path" && eq.symbol('='))
            || (s.tokens.first().is_some_and(|t| t.word("def") || t.word("class"))
                && s.tokens.get(1).is_some_and(|t| t.word("Path")))
    }) { return vec![]; }
    let mut functions = BTreeMap::<String, Vec<Target>>::new();
    let mut variables = BTreeMap::new();
    let mut found = BTreeSet::new();
    let mut i = 0;
    while i < statements.len() {
        let statement = &statements[i];
        if statement.indent != 0 {
            invalidate(&statement.tokens, &mut variables);
            i += 1;
            continue;
        }
        let tokens = &statement.tokens;
        if tokens.first().is_some_and(|t| t.word("def")) {
            let end = (i + 1..statements.len())
                .find(|&j| statements[j].indent == 0)
                .unwrap_or(statements.len());
            if let Some(Token::Word(name)) = tokens.get(1) {
                let mut parameters = BTreeMap::new();
                // Only simple positional parameters; other signatures are unresolved.
                if tokens.get(2).is_some_and(|t| t.symbol('(')) {
                    let mut at = 3;
                    let mut index = 0;
                    while let Some(Token::Word(parameter)) = tokens.get(at) {
                        parameters.insert(parameter.clone(), Target::Parameter(index));
                        index += 1;
                        at += 1;
                        if !tokens.get(at).is_some_and(|t| t.symbol(',')) {
                            break;
                        }
                        at += 1;
                    }
                    if tokens.get(at).is_some_and(|t| t.symbol(')'))
                        && tokens.get(at + 1).is_some_and(|t| t.symbol(':'))
                    {
                        let base = statements.get(i + 1).map_or(0, |s| s.indent);
                        let mut writes = BTreeSet::new();
                        for s in &statements[i + 1..end] {
                            if s.indent == base {
                                if s.tokens
                                    .first()
                                    .is_some_and(|t| t.word("return") || t.word("raise"))
                                {
                                    break;
                                }
                                analyze(&s.tokens, &mut parameters, &functions, &mut writes);
                            } else {
                                invalidate(&s.tokens, &mut parameters);
                            }
                        }
                        functions.insert(name.clone(), writes.into_iter().collect());
                    }
                }
            }
            i = end;
            continue;
        }
        if tokens
            .first()
            .is_some_and(|t| t.word("return") || t.word("raise"))
        {
            break;
        }
        if let [Token::Word(name), eq, ..] = tokens.as_slice() {
            if eq.symbol('=') {
                functions.remove(name);
            }
        }
        analyze(tokens, &mut variables, &functions, &mut found);
        i += 1;
    }
    found
        .into_iter()
        .filter_map(|p| match p {
            Target::Literal(p) => Some(p),
            _ => None,
        })
        .collect()
}

fn invalidate(tokens: &[Token], vars: &mut BTreeMap<String, Target>) {
    if let [Token::Word(name), eq, ..] = tokens {
        if eq.symbol('=') || eq.symbol('+') || eq.symbol('/') {
            vars.remove(name);
        }
    }
}

fn path(tokens: &[Token], vars: &BTreeMap<String, Target>) -> Option<(Target, usize)> {
    if let Some(Token::Word(name)) = tokens.first() {
        if name == "Path" && tokens.get(1)?.symbol('(') && tokens.get(3)?.symbol(')') {
            return Some((
                match &tokens[2] {
                    Token::Literal(p) => Target::Literal(p.clone()),
                    Token::Word(v) => vars.get(v)?.clone(),
                    _ => return None,
                },
                4,
            ));
        }
        return vars.get(name).cloned().map(|p| (p, 1));
    }
    None
}
fn analyze(
    tokens: &[Token],
    vars: &mut BTreeMap<String, Target>,
    functions: &BTreeMap<String, Vec<Target>>,
    found: &mut BTreeSet<Target>,
) {
    if let [Token::Word(name), equals, rest @ ..] = tokens {
        if equals.symbol('=') {
            let value = path(rest, vars)
                .filter(|(_, used)| *used == rest.len())
                .map(|(p, _)| p);
            vars.remove(name);
            if let Some(value) = value.filter(|_| vars.len() < MAX_PATH_VARIABLES) {
                vars.insert(name.clone(), value);
            }
            return;
        }
    }
    let writer = if tokens.first().is_some_and(|t| t.word("with")) {
        &tokens[1..]
    } else {
        tokens
    };
    if let Some((target, used)) = path(writer, vars) {
        if writer.get(used).is_some_and(|t| t.symbol('.'))
            && writer.get(used + 2).is_some_and(|t| t.symbol('('))
        {
            let write = writer
                .get(used + 1)
                .is_some_and(|t| t.word("write_text") || t.word("write_bytes"));
            let open = writer.get(used + 1).is_some_and(|t| t.word("open"))
                && matches!(writer.get(used+3), Some(Token::Literal(mode)) if ["w","wb","w+","wb+","a","ab","a+","ab+","x","xb"].contains(&mode.as_str()));
            if write || open {
                found.insert(target);
            }
        }
    }
    // Summarized helpers must be called, not merely mentioned in text or defined.
    if let Some(Token::Word(name)) = tokens.first() {
        if let Some(summary) = functions
            .get(name)
            .filter(|_| tokens.get(1).is_some_and(|t| t.symbol('(')))
        {
            let mut arguments = Vec::new();
            let (mut start, mut depth) = (2, 0usize);
            for (at, t) in tokens.iter().enumerate().skip(2) {
                if depth == 0 && (t.symbol(',') || t.symbol(')')) {
                    let arg = &tokens[start..at];
                    let value = match arg {
                        [Token::Literal(p)] => Some(Target::Literal(p.clone())),
                        _ => path(arg, vars)
                            .filter(|(_, n)| *n == arg.len())
                            .map(|(p, _)| p),
                    };
                    arguments.push(value);
                    start = at + 1;
                    if t.symbol(')') {
                        break;
                    }
                }
                if t.symbol('(') || t.symbol('[') || t.symbol('{') {
                    depth += 1;
                }
                if t.symbol(')') || t.symbol(']') || t.symbol('}') {
                    depth = depth.saturating_sub(1);
                }
            }
            for target in summary {
                match target {
                    Target::Parameter(index) => {
                        if let Some(Some(value)) = arguments.get(*index) {
                            found.insert(value.clone());
                        }
                    }
                    Target::Literal(p) => {
                        found.insert(Target::Literal(p.clone()));
                    }
                }
            }
        }
    }
}

fn tokenize(source: &str) -> Option<Vec<Statement>> {
    let bytes = source.as_bytes();
    let (mut at, mut indent, mut depth, mut count) = (0, 0, 0usize, 0);
    let mut start = true;
    let mut tokens = Vec::new();
    let mut statements = Vec::new();
    while at < bytes.len() {
        if count >= MAX_TOKENS {
            return None;
        }
        match bytes[at] {
            b' ' | b'\t' | b'\r' => {
                if start && depth == 0 {
                    indent += if bytes[at] == b'\t' { 8 } else { 1 };
                }
                at += 1;
            }
            b'#' => {
                at += source[at..].find('\n').unwrap_or(bytes.len() - at);
            }
            b'\n' | b';' => {
                if depth == 0 && !tokens.is_empty() {
                    statements.push(Statement {
                        indent,
                        tokens: std::mem::take(&mut tokens),
                    });
                }
                at += 1;
                if depth == 0 && bytes[at - 1] == b'\n' {
                    indent = 0;
                    start = true;
                }
            }
            b'\'' | b'"' => {
                let quote = bytes[at];
                let triple = bytes
                    .get(at..at + 3)
                    .is_some_and(|s| s == [quote, quote, quote]);
                let width = if triple { 3 } else { 1 };
                at += width;
                let mut value = String::new();
                let mut known = true;
                loop {
                    let ch = *bytes.get(at)?;
                    if bytes
                        .get(at..at + width)
                        .is_some_and(|s| s.iter().all(|c| *c == quote))
                    {
                        at += width;
                        break;
                    }
                    if ch == b'\\' {
                        at += 1;
                        // Even an unresolved escape consumes the whole character.
                        // Advancing by one byte could split a non-ASCII code point.
                        let escaped = source[at..].chars().next()?;
                        let ch = match escaped {
                            '\\' => '\\',
                            '\'' => '\'',
                            '"' => '"',
                            'n' => '\n',
                            'r' => '\r',
                            't' => '\t',
                            _ => {
                                known = false;
                                escaped
                            }
                        };
                        if value.len() <= MAX_PATH_BYTES {
                            value.push(ch);
                        }
                        at += escaped.len_utf8();
                    } else {
                        let ch = source[at..].chars().next()?;
                        if value.len() <= MAX_PATH_BYTES {
                            value.push(ch);
                        }
                        at += ch.len_utf8();
                    }
                }
                // Prefixes (especially f strings) are deliberately unresolved.
                if matches!(tokens.last(),Some(Token::Word(prefix)) if ["f","r","b","u","fr","rf"].contains(&prefix.as_str()))
                {
                    tokens.pop();
                    known = false;
                }
                tokens.push(if known && value.len() <= MAX_PATH_BYTES {
                    Token::Literal(value)
                } else {
                    Token::Unknown
                });
                count += 1;
                start = false;
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let begin = at;
                at += 1;
                while bytes
                    .get(at)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
                {
                    at += 1;
                }
                tokens.push(Token::Word(source[begin..at].into()));
                count += 1;
                start = false;
            }
            c => {
                let ch = source[at..].chars().next()?;
                if matches!(c, b'(' | b'[' | b'{') {
                    depth += 1;
                }
                if matches!(c, b')' | b']' | b'}') {
                    depth = depth.checked_sub(1)?;
                }
                tokens.push(Token::Symbol(ch));
                count += 1;
                start = false;
                at += ch.len_utf8();
            }
        }
    }
    if depth != 0 {
        return None;
    }
    if !tokens.is_empty() {
        statements.push(Statement { indent, tokens });
    }
    Some(statements)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn literal_paths_helpers_and_write_modes() {
        let source = "from pathlib import Path\ndef replace(path, old, new):\n    p = Path(path)\n    with p.open('w', encoding='utf-8') as f:\n        f.write(new)\nreplace('src/a.rs', 'old', 'new')\np = Path('src/b.rs')\nwith p.open('w') as f:\n    f.write('new')\nPath('c.txt').write_text('ok')\n";
        assert_eq!(paths(source), ["c.txt", "src/a.rs", "src/b.rs"]);
    }
    #[test]
    fn non_ascii_escapes_remain_unknown_without_breaking_utf8_boundaries() {
        for ch in ['é', '中', '。', '😀'] {
            let source = format!("from pathlib import Path\nPath('\\{ch}.txt').write_text('ok')");
            assert!(tokenize(&source).is_some(), "escaped path: {ch}");
            assert!(paths(&source).is_empty(), "unknown path escape: {ch}");
            let source =
                format!("from pathlib import Path\nPath('file.txt').write_text('\\{ch}after')");
            assert_eq!(paths(&source), ["file.txt"], "escaped content: {ch}");
            assert!(tokenize(&format!("'\\{ch}")).is_none());
        }
    }

    #[test]
    fn read_only_dynamic_uncalled_and_quoted_code_are_not_writes() {
        for source in [
            "p=Path('a'); p.read_text()",
            "p=Path('a'); p=unknown(); p.write_text('x')",
            "if False:\n    Path('a').write_text('x')",
            "def never(path):\n    Path(path).write_text('x')",
            "text=\"Path('a').write_text('x')\"",
            "# Path('a').write_text('x')",
            "Path(f'{name}.txt').write_text('x')",
            "for name in names:\n    Path(name).write_text('x')",
            "if False:\n    text='ignored'; Path('a').write_text('x')",
            "p=Path('a')\nif condition:\n    p=Path('b')\np.write_text('x')",
            "Path=fake\nPath('a').write_text('x')",
            "import os\nos.chdir('elsewhere')\nPath('a').write_text('x')",
            "def no_write(path):\n    return\n    Path(path).write_text('x')\nno_write('a')",
            "def helper(path):\n    Path(path).write_text('x')\nhelper=print\nhelper('a')",
        ] {
            assert!(
                paths(&format!("from pathlib import Path\n{source}")).is_empty(),
                "{source}"
            );
        }
    }
}
