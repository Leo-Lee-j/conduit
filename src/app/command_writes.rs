//! Recover explicit PowerShell write targets from durable command records.
//! This is a bounded, conservative syntax reader, never a shell evaluator. It
//! reports paths only: command success cannot reconstruct before/after text.
use super::ChatItem;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

const MAX_COMMAND_BYTES: usize = 2 * 1024 * 1024;
const MAX_TOKENS: usize = 100_000;
const MAX_PATH_BYTES: usize = 32 * 1024;
const MAX_PATH_VARIABLES: usize = 256;

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    Literal(String),
    Unknown,
    Script(String),
    Symbol(char),
}
impl Token {
    fn word(&self, expected: &str) -> bool {
        matches!(self, Self::Word(value) if value.eq_ignore_ascii_case(expected))
    }
    fn symbol(&self, expected: char) -> bool {
        *self == Self::Symbol(expected)
    }
}

mod python;

/// Advisory only. Match command positions, never arbitrary text in arguments.
/// Unrecognized syntax must not be used to infer a read-only operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CommandImpact {
    Push,
    Delete,
    PushAndDelete,
}

pub(super) fn command_impact(source: &str) -> Option<CommandImpact> {
    if source.len() > 16 * 1024 {
        return None;
    }
    let tokens = unwrap_shell(tokenize(source)?)?;
    let mut push = false;
    let mut delete = false;
    for part in tokens.split(|t| matches!(t, Token::Symbol(';' | '\n' | '&' | '|'))) {
        let Some((Token::Word(exe), args)) = part.split_first() else {
            continue;
        };
        let name = exe.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
        match name.strip_suffix(".exe").unwrap_or(&name) {
            "rm" | "rmdir" | "del" | "erase" | "remove-item" | "unlink" => delete = true,
            "git" => {
                let mut args = args;
                while let [Token::Word(flag), _, rest @ ..] = args
                    && flag == "-C"
                {
                    args = rest;
                }
                if let Some(cmd) = args.first() {
                    push |= cmd.word("push");
                    delete |= cmd.word("rm");
                }
            }
            _ => {}
        }
    }
    match (push, delete) {
        (true, true) => Some(CommandImpact::PushAndDelete),
        (true, false) => Some(CommandImpact::Push),
        (false, true) => Some(CommandImpact::Delete),
        _ => None,
    }
}

#[derive(Clone, Default)]
pub(super) struct Evidence {
    pub paths: Vec<String>,
    /// A failed process can have already written files. Its targets are only
    /// candidates; never replace a known diff or claim a successful edit.
    pub uncertain: bool,
}

#[cfg(test)]
pub(super) fn paths(item: &ChatItem, root: &str) -> Vec<String> {
    evidence(item, root)
        .filter(|e| !e.uncertain)
        .map_or_else(Vec::new, |e| e.paths)
}

pub(super) fn is_write(item: &ChatItem) -> bool {
    // Row classification is synchronous. Bound it independently of the larger
    // background parser and don't scan large command outputs on the UI thread.
    if item.input.len() > 64 * 1024 {
        return false;
    }
    let input = item.input.to_ascii_lowercase();
    [
        "write_text",
        "write_bytes",
        ".open(",
        "writeall",
        "appendall",
        "set-content",
        "add-content",
        "out-file",
    ]
    .iter()
    .any(|marker| input.contains(marker))
        && evidence(item, "").is_some()
}

pub(super) fn evidence(item: &ChatItem, root: &str) -> Option<Evidence> {
    if item.kind != crate::domain::ItemKind::Tool
        || super::tool_running(item)
        || item.status == crate::message_status::ToolStatus::Denied
        || item.status == crate::message_status::ToolStatus::Interrupted
        || item.status == crate::message_status::ToolStatus::Cancelled
        || [
            "denied",
            "declined",
            "aborted",
            "interrupted",
            "cancelled",
            "canceled",
        ]
        .iter()
        .any(|s| item.status.eq_ignore_ascii_case(s))
        || item
            .approval
            .as_ref()
            .is_some_and(|a| a.status != crate::message_status::ApprovalStatus::Allowed)
    {
        return None;
    }
    let (command, cwd, failed) = command(item, root)?;
    let tokens = tokenize(&command).and_then(unwrap_shell)?;
    let mut python_paths = BTreeSet::new();
    for (at, token) in tokens.iter().enumerate() {
        let script = if let Token::Script(script) = token {
            let tail = &tokens[at + 1..];
            (tail.first().is_some_and(|t| t.symbol('|'))
                && tail.get(1).is_some_and(python_executable)
                && tail.get(2).is_some_and(|t| t.word("-"))
                && tail.get(3).is_none_or(|t| t.symbol(';') || t.symbol('\n')))
            .then_some(script)
        } else if matches!(token, Token::Word(_))
            && python_executable(token)
            && (at == 0 || tokens[at - 1].symbol(';') || tokens[at - 1].symbol('\n'))
            && tokens.get(at + 1).is_some_and(|t| t.word("-c"))
        {
            match tokens.get(at + 2) {
                Some(Token::Literal(script)) => Some(script),
                _ => None,
            }
        } else {
            None
        };
        if let Some(script) = script {
            for path in python::paths(script) {
                insert_path(&path, &cwd, &mut python_paths);
            }
        }
    }
    // Shell-level control flow or cwd changes also invalidate Python attribution.
    if tokens.iter().any(|t| {
        matches!(t, Token::Symbol('{' | '}' | '&'))
            || [
                "if",
                "else",
                "for",
                "foreach",
                "while",
                "function",
                "return",
                "exit",
                "throw",
                "cd",
                "chdir",
                "Set-Location",
                "Push-Location",
                "Pop-Location",
                "Invoke-Expression",
                "iex",
            ]
            .iter()
            .any(|w| t.word(w))
    }) {
        return None;
    }
    if tokens
        .windows(2)
        .any(|p| p[0].symbol('|') && p[1].symbol('|'))
    {
        return None;
    }
    if failed {
        return (!python_paths.is_empty()).then(|| Evidence {
            paths: python_paths.into_iter().collect(),
            uncertain: true,
        });
    }
    let mut paths = powershell_paths(&tokens, &cwd);
    paths.extend(python_paths);
    (!paths.is_empty()).then(|| Evidence {
        paths: paths.into_iter().collect(),
        uncertain: false,
    })
}

fn python_executable(token: &Token) -> bool {
    matches!(token, Token::Word(name) | Token::Literal(name) if
        matches!(name.rsplit(['/', '\\']).next().unwrap_or("").to_ascii_lowercase().as_str(), "python" | "python.exe" | "python3" | "python3.exe"))
}

fn insert_path(path: &str, cwd: &str, paths: &mut BTreeSet<String>) {
    if path.is_empty() || path.len() > MAX_PATH_BYTES || path.contains(['\0', '\n', '\r', '*', '?'])
    {
        return;
    }
    let path = Path::new(path);
    if path.file_name().is_some() {
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            Path::new(cwd).join(path)
        };
        paths.insert(path.to_string_lossy().into_owned());
    }
}

fn powershell_paths(tokens: &[Token], cwd: &str) -> BTreeSet<String> {
    // Branches, loops, functions, dot sourcing, invocation and directory changes
    // need execution to resolve. Do not attribute their possible writes.
    if tokens.iter().any(|token| {
        matches!(token, Token::Symbol('{' | '}' | '&'))
            || [
                "if",
                "else",
                "foreach",
                "for",
                "while",
                "do",
                "switch",
                "function",
                "filter",
                "try",
                "trap",
                "return",
                "exit",
                "throw",
                "break",
                "continue",
                ".",
                "cd",
                "chdir",
                "Set-Location",
                "Push-Location",
                "Pop-Location",
                "sl",
                "pushd",
                "popd",
                "Invoke-Expression",
                "iex",
                "Set-Variable",
                "Remove-Variable",
                "Clear-Variable",
                "sv",
                "rv",
                "clv",
            ]
            .iter()
            .any(|word| token.word(word))
    }) {
        return BTreeSet::new();
    }
    if tokens
        .windows(2)
        .any(|pair| pair[0].symbol('|') && pair[1].symbol('|'))
    {
        return BTreeSet::new();
    }
    let mut variables = BTreeMap::new();
    let mut paths = BTreeSet::new();
    let (mut start, mut depth) = (0, 0usize);
    for (i, token) in tokens.iter().enumerate() {
        match token {
            Token::Symbol('(' | '[') => depth += 1,
            Token::Symbol(')' | ']') => depth = depth.saturating_sub(1),
            Token::Symbol('\n' | ';') if depth == 0 => {
                statement(&tokens[start..i], cwd, &mut variables, &mut paths);
                start = i + 1;
            }
            _ => {}
        }
    }
    statement(&tokens[start..], cwd, &mut variables, &mut paths);
    paths
}

fn command(item: &ChatItem, root: &str) -> Option<(String, String, bool)> {
    let input: serde_json::Value = serde_json::from_str(&item.input).ok()?;
    if input.get("server").is_some() || input.get("tool").is_some() {
        return None;
    }
    let command = input
        .get("command")
        .or_else(|| input.get("cmd"))?
        .as_str()?;
    if command.len() > MAX_COMMAND_BYTES {
        return None;
    }
    // Require a recorded process result, not merely a completed call envelope.
    let result: serde_json::Value = serde_json::from_str(&item.detail).ok()?;
    let failed = result
        .get("exitCode")
        .or_else(|| result.get("exit_code"))?
        .as_i64()?
        != 0
        || super::tool_failed(item);
    if !failed && !super::tool_succeeded(item) {
        return None;
    }
    let output = result.get("output").and_then(|v| v.as_str()).unwrap_or("");
    if output.contains("FullyQualifiedErrorId")
        || output.contains("CategoryInfo")
        || (failed
            && ["SyntaxError:", "IndentationError:", "TabError:"]
                .iter()
                .any(|s| output.contains(s)))
    {
        return None;
    }
    let cwd = input
        .get("cwd")
        .or_else(|| input.get("workdir"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(root);
    let cwd = if cwd.starts_with("file:") {
        url::Url::parse(cwd)
            .ok()?
            .to_file_path()
            .ok()?
            .to_string_lossy()
            .into_owned()
    } else if Path::new(cwd).is_absolute() {
        cwd.to_owned()
    } else {
        Path::new(root).join(cwd).to_string_lossy().into_owned()
    };
    // Codex may persist a shell-escaped display of argv instead of the raw
    // PowerShell script (including adjacent quote fragments around `$`). Decode
    // only a quoted PowerShell executable followed by one -Command argument.
    let decoded = if command.starts_with(['\"', '\'']) {
        shlex::split(command).and_then(|args| {
            let name = args
                .first()?
                .rsplit(['/', '\\'])
                .next()?
                .to_ascii_lowercase();
            if !matches!(
                name.as_str(),
                "powershell" | "powershell.exe" | "pwsh" | "pwsh.exe"
            ) {
                return None;
            }
            let at = args
                .iter()
                .position(|s| s.eq_ignore_ascii_case("-Command") || s.eq_ignore_ascii_case("-c"))?;
            (args.len() == at + 2).then(|| args[at + 1].clone())
        })
    } else {
        None
    };
    let command = decoded.map_or_else(
        || command.to_owned(),
        |script| format!("powershell -Command {script}"),
    );
    Some((command, cwd, failed))
}

fn tokenize(source: &str) -> Option<Vec<Token>> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if tokens.len() >= MAX_TOKENS {
            return None;
        }
        match bytes[i] {
            b' ' | b'\t' | b'\r' => i += 1,
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'<' if bytes.get(i + 1) == Some(&b'#') => {
                i += 2 + source[i + 2..].find("#>")? + 2;
            }
            b'@' if matches!(bytes.get(i + 1), Some(b'\'' | b'"')) => {
                let quote = bytes[i + 1];
                i += 2;
                while matches!(bytes.get(i), Some(b' ' | b'\r' | b'\t')) {
                    i += 1;
                }
                if bytes.get(i) != Some(&b'\n') {
                    return None;
                }
                i += 1;
                let begin = i;
                let end;
                loop {
                    if bytes.get(i) == Some(&quote) && bytes.get(i + 1) == Some(&b'@') {
                        end = i;
                        i += 2;
                        break;
                    }
                    i += source[i..].find('\n')? + 1;
                }
                // Only single-quoted here-strings are literal; double-quoted
                // bodies can expand variables before Python sees them.
                tokens.push(if quote == b'\'' {
                    Token::Script(source[begin..end].into())
                } else {
                    Token::Unknown
                });
            }
            b'\'' | b'"' => {
                let quote = bytes[i];
                i += 1;
                let mut value = String::new();
                let mut literal = true;
                loop {
                    let ch = *bytes.get(i)?;
                    if ch == quote {
                        i += 1;
                        if bytes.get(i) == Some(&quote) {
                            value.push(quote as char);
                            i += 1;
                        } else {
                            break;
                        }
                    } else if quote == b'"' && ch == b'`' {
                        i += 1;
                        // A backtick escapes a character, not one UTF-8 byte.
                        // Keep the cursor on a character boundary for the next slice.
                        let escaped = source[i..].chars().next()?;
                        value.push(match escaped {
                            'n' => '\n',
                            'r' => '\r',
                            't' => '\t',
                            _ => escaped,
                        });
                        i += escaped.len_utf8();
                    } else {
                        literal &= quote != b'"' || ch != b'$';
                        let ch = source[i..].chars().next()?;
                        value.push(ch);
                        i += ch.len_utf8();
                    }
                }
                tokens.push(if literal {
                    Token::Literal(value)
                } else {
                    Token::Unknown
                });
            }
            b'\n' | b';' | b'|' | b'(' | b')' | b'[' | b']' | b'{' | b'}' | b'=' | b',' | b'+'
            | b'&' | b'>' => {
                tokens.push(Token::Symbol(bytes[i] as char));
                i += 1;
            }
            b'`' => return None, // Continuations/escaped identifiers require shell semantics.
            _ => {
                let start = i;
                while i < bytes.len() && !b" \t\r\n;|()[]{}=,+&>'\"`#".contains(&bytes[i]) {
                    i += 1;
                }
                if i == start {
                    return None;
                }
                tokens.push(Token::Word(source[start..i].to_owned()));
            }
        }
    }
    let mut nesting = Vec::new();
    for token in &tokens {
        if let Token::Symbol(ch) = token {
            match ch {
                '(' | '[' | '{' => {
                    nesting.push(*ch);
                    if nesting.len() > 64 {
                        return None;
                    }
                }
                ')' | ']' | '}' => {
                    let expected = match ch {
                        ')' => '(',
                        ']' => '[',
                        _ => '{',
                    };
                    if nesting.pop() != Some(expected) {
                        return None;
                    }
                }
                _ => {}
            }
        }
    }
    nesting.is_empty().then_some(tokens)
}

fn unwrap_shell(mut tokens: Vec<Token>) -> Option<Vec<Token>> {
    let mut shell = false;
    for _ in 0..4 {
        let name = match tokens.first()? {
            Token::Word(s) | Token::Literal(s) => s,
            _ => break,
        };
        let name = name.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
        if !matches!(
            name.as_str(),
            "powershell" | "powershell.exe" | "pwsh" | "pwsh.exe"
        ) {
            break;
        }
        let at = tokens
            .iter()
            .position(|t| t.word("-Command") || t.word("-c"))?;
        shell = true;
        tokens.drain(..=at);
        if let [Token::Literal(script)] = &tokens[..] {
            tokens = tokenize(script)?;
        }
    }
    if shell && tokens.first()?.symbol('{') && tokens.last()?.symbol('}') {
        tokens.remove(0);
        tokens.pop();
    }
    Some(tokens)
}

fn statement(
    tokens: &[Token],
    cwd: &str,
    variables: &mut BTreeMap<String, String>,
    paths: &mut BTreeSet<String>,
) {
    if tokens.len() >= 3 && tokens[1].symbol('=') {
        if let Token::Word(name) = &tokens[0] {
            let name = name.to_ascii_lowercase();
            let value = expression(&tokens[2..], cwd, variables);
            variables.remove(&name);
            if name.starts_with('$')
                && variables.len() < MAX_PATH_VARIABLES
                && let Some(value) = value.filter(|s| s.len() <= MAX_PATH_BYTES)
            {
                variables.insert(name, value);
            }
        }
        return;
    }
    if let Some(Token::Word(name)) = tokens.first()
        && name.starts_with('$')
        && tokens.get(1).is_some_and(|t| t.symbol('+'))
    {
        variables.remove(&name.to_ascii_lowercase());
        return;
    }
    let target = if tokens.len() > 6
        && tokens[0].symbol('[')
        && tokens[2].symbol(']')
        && (tokens[1].word("IO.File") || tokens[1].word("System.IO.File"))
        && [
            "::WriteAllText",
            "::WriteAllLines",
            "::WriteAllBytes",
            "::AppendAllText",
            "::AppendAllLines",
        ]
        .iter()
        .any(|s| tokens[3].word(s))
        && tokens[4].symbol('(')
        && tokens.last().is_some_and(|t| t.symbol(')'))
    {
        let (mut end, mut depth) = (5, 0usize);
        while end < tokens.len() {
            match tokens[end] {
                Token::Symbol('(') => depth += 1,
                Token::Symbol(')') => depth = depth.checked_sub(1).unwrap_or(usize::MAX),
                Token::Symbol(',') if depth == 0 => break,
                _ => {}
            }
            end += 1;
        }
        (end < tokens.len())
            .then(|| expression(&tokens[5..end], cwd, variables))
            .flatten()
    } else {
        // A pipeline's final writer is explicit; quoted input has already been
        // collapsed into a single token and cannot manufacture a pipe or writer.
        let at = tokens
            .iter()
            .rposition(|t| t.symbol('|'))
            .map_or(0, |i| i + 1);
        cmdlet_target(&tokens[at..], cwd, variables)
    };
    if let Some(path) = target.filter(|s| {
        !s.is_empty() && s.len() <= MAX_PATH_BYTES && !s.contains(['\0', '\n', '\r', '*', '?'])
    }) {
        let path = Path::new(&path);
        if path.file_name().is_some() {
            let path = if path.is_absolute() {
                path.to_path_buf()
            } else {
                Path::new(cwd).join(path)
            };
            paths.insert(path.to_string_lossy().into_owned());
        }
    }
}

fn cmdlet_target(
    tokens: &[Token],
    cwd: &str,
    variables: &BTreeMap<String, String>,
) -> Option<String> {
    if !["Set-Content", "Add-Content", "Out-File"]
        .iter()
        .any(|name| tokens.first().is_some_and(|t| t.word(name)))
    {
        return None;
    }
    if tokens
        .iter()
        .any(|t| matches!(t, Token::Word(s) if s.to_ascii_lowercase().starts_with("-whatif") || s.to_ascii_lowercase().starts_with("-confirm")))
    {
        return None;
    }
    for (i, token) in tokens.iter().enumerate().skip(1) {
        if token.word("-LiteralPath") || token.word("-Path") || token.word("-FilePath") {
            let (value, rest) = atom(&tokens[i + 1..])?;
            if rest.first().is_some_and(|t| t.symbol('+') || t.symbol('.')) {
                return None;
            }
            return expression(value, cwd, variables);
        }
    }
    // Only an unambiguous first positional argument is accepted.
    let (value, _) = atom(tokens.get(1..)?)?;
    expression(value, cwd, variables)
}

fn atom(tokens: &[Token]) -> Option<(&[Token], &[Token])> {
    let first = tokens.first()?;
    if !first.symbol('(') {
        return Some(tokens.split_at(1));
    }
    let mut depth = 0usize;
    for (i, token) in tokens.iter().enumerate() {
        if token.symbol('(') {
            depth += 1;
        }
        if token.symbol(')') {
            depth -= 1;
            if depth == 0 {
                return Some(tokens.split_at(i + 1));
            }
        }
    }
    None
}

fn expression(
    mut tokens: &[Token],
    cwd: &str,
    variables: &BTreeMap<String, String>,
) -> Option<String> {
    while tokens.first().is_some_and(|t| t.symbol('(')) {
        let (head, tail) = atom(tokens)?;
        if !tail.is_empty() {
            return None;
        }
        tokens = &head[1..head.len() - 1];
    }
    if let [Token::Literal(value)] = tokens {
        return Some(value.clone());
    }
    if let [Token::Word(value)] = tokens {
        return if ["Get-Location", "$pwd", "$pwd.path"]
            .iter()
            .any(|s| value.eq_ignore_ascii_case(s))
        {
            Some(cwd.into())
        } else if value.starts_with('$') {
            variables.get(&value.to_ascii_lowercase()).cloned()
        } else {
            None
        };
    }
    if !tokens.first()?.word("Join-Path") {
        return None;
    }
    tokens = &tokens[1..];
    if tokens.first().is_some_and(|t| t.word("-Path")) {
        tokens = &tokens[1..];
    }
    let (parent, mut remaining) = atom(tokens)?;
    if remaining.first().is_some_and(|t| t.word("-ChildPath")) {
        remaining = &remaining[1..];
    }
    let (child, remaining) = atom(remaining)?;
    if !remaining.is_empty() {
        return None;
    }
    let parent = expression(parent, cwd, variables)?;
    let child = expression(child, cwd, variables)?;
    if parent.len().checked_add(child.len())? > MAX_PATH_BYTES {
        return None;
    }
    Some(
        PathBuf::from(parent)
            .join(child)
            .to_string_lossy()
            .into_owned(),
    )
}

#[cfg(test)]
mod tests;
