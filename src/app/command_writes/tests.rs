use super::*;
use serde_json::json;

fn command(script: &str) -> ChatItem {
    serde_json::from_value(json!({
        "key":"command", "kind":"Tool", "text":"exec_command", "status":"completed",
        "input":json!({"cmd":script,"workdir":"C:/project"}).to_string(),
        "detail":json!({"output":"written", "exitCode":0}).to_string()
    }))
    .unwrap()
}
fn found(script: &str) -> Vec<String> {
    paths(&command(script), "C:/project")
        .into_iter()
        .map(|s| s.replace('\\', "/"))
        .collect()
}

#[test]
fn powershell_session_recovers_literal_join_path_and_reassigned_targets() {
    // Same syntax as the reported historical session, with a representative
    // here-string that itself contains write-looking source and braces.
    let script = "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe -Command powershell.exe -Command {\n$content = @'\nextends VBoxContainer\n[IO.File]::WriteAllText('not-executed.gd', 'example')\n{ example }\n'@\n[IO.File]::WriteAllText((Join-Path (Get-Location) 'scripts/ui/chronicle_view.gd'), $content, [Text.UTF8Encoding]::new($false))\n$path = Join-Path (Get-Location) 'scripts/ui/game_screen.gd'\n$source = [IO.File]::ReadAllText($path)\n$source = $source.Replace('old', 'new')\n[IO.File]::WriteAllText($path, $source, [Text.UTF8Encoding]::new($false))\n$path = Join-Path (Get-Location) 'tests/chronicle_ui_test.gd'\n[IO.File]::WriteAllText($path, $content)\n}";
    assert_eq!(
        found(script),
        [
            "C:/project/scripts/ui/chronicle_view.gd",
            "C:/project/scripts/ui/game_screen.gd",
            "C:/project/tests/chronicle_ui_test.gd"
        ]
    );
}

#[test]
fn powershell_supports_spaces_unicode_case_cmdlets_and_file_uri_cwd() {
    assert_eq!(
        found(
            r#"$ROOT = 'C:/project'; $Path = Join-Path -Path $root -ChildPath '中文 file.txt'; [system.io.file]::WriteAllBytes($path, $bytes); 'hello' | Set-Content -Encoding utf8 -LiteralPath 'nested/file.txt'; Out-File -FilePath "out.txt"; Add-Content 'append.txt' 'line'"#
        ),
        [
            "C:/project/append.txt",
            "C:/project/nested/file.txt",
            "C:/project/out.txt",
            "C:/project/中文 file.txt"
        ]
    );
    let mut item = command("[IO.File]::WriteAllText('local.txt', 'new')");
    item.input = json!({"command":"[IO.File]::WriteAllText('local.txt', 'new')", "cwd":"file:///C:/project/nested"}).to_string();
    assert_eq!(
        paths(&item, "C:/project")[0].replace('\\', "/"),
        "C:/project/nested/local.txt"
    );
    assert_eq!(
        found(r#"pwsh -NoProfile -Command "Set-Content -LiteralPath 'quoted.txt' -Value 'new'""#),
        ["C:/project/quoted.txt"]
    );
}

#[test]
fn powershell_backtick_escapes_preserve_complete_unicode_characters() {
    for ch in ['x', 'é', '中', '。', '😀'] {
        let source = format!("\"before`{ch}after\"");
        assert_eq!(
            tokenize(&source),
            Some(vec![Token::Literal(format!("before{ch}after"))]),
            "escaped character: {ch}"
        );
    }
    // The reported panic split the full stop at byte 502 (its start was 501).
    let prefix = "x".repeat(499);
    assert_eq!(
        tokenize(&format!("\"{prefix}`。after\"")),
        Some(vec![Token::Literal(format!("{prefix}。after"))])
    );
    assert_eq!(
        tokenize("\"`n`r`t`\"``中文`$\""),
        Some(vec![Token::Literal("\n\r\t\"`中文$".into())])
    );
}

#[test]
fn powershell_unicode_escapes_keep_write_targets_in_direct_and_wrapped_commands() {
    let script = "Set-Content -LiteralPath \"`中文`😀.txt\" -Value \"内容`。后续\"";
    let expected = ["C:/project/中文😀.txt"];
    assert_eq!(found(script), expected);
    assert!(is_write(&command(script)));
    let escaped = shlex::try_join(["powershell.exe", "-Command", script]).unwrap();
    assert_eq!(found(&escaped), expected);
    assert!(is_write(&command(&escaped)));
}

#[test]
fn powershell_unterminated_unicode_escapes_are_rejected_without_panicking() {
    for source in ["\"`", "\"`中", "\"`😀", "\"value`。trailing"] {
        assert_eq!(tokenize(source), None, "unterminated string: {source}");
        assert!(found(&format!("Set-Content 'file.txt' {source}")).is_empty());
    }
}

#[test]
fn powershell_ignores_readonly_examples_uncertain_paths_and_control_flow() {
    for script in [
        "# [IO.File]::WriteAllText('comment.txt', 'new')\nGet-Content 'read.txt'",
        "<# [IO.File]::WriteAllText('comment.txt','new') #>\nWrite-Output 'Set-Content fake.txt example'",
        "$source = \"[IO.File]::WriteAllText('source.txt', 'example')\"",
        "$source = @'\n[IO.File]::WriteAllText('here.txt','example')\n'@",
        "$path='stale.txt'; $path=Get-Target; [IO.File]::WriteAllText($path, 'new')",
        "if ($false) { [IO.File]::WriteAllText('conditional.txt','new') }",
        "function Example { [IO.File]::WriteAllText('function.txt','new') }",
        "Set-Location nested; [IO.File]::WriteAllText('wrong-root.txt','new')",
        "[IO.File]::WriteAllText((Get-Target), 'new')",
        "[IO.File]::WriteAllText(\"$env:TEMP/out.txt\", 'new')",
        "Set-Content -WhatIf -Path 'dry-run.txt' -Value 'new'",
        "Set-Content -Path '*.txt' -Value 'new'",
        "echo 'Set-Content bad.txt new'",
        "{ Set-Content 'not-invoked.txt' 'new' }",
        "Write-Output ok || Set-Content 'not-run.txt' 'new'",
        "$path='part'; Set-Content -Path ($path) + '.txt' -Value 'new'",
        "[IO.File]::WriteAllText('unterminated.txt, 'new')",
    ] {
        assert!(found(script).is_empty(), "unexpected write: {script}");
    }
}

#[test]
fn powershell_requires_successful_command_evidence_and_bounded_input() {
    let original = command("[IO.File]::WriteAllText('file.txt','new')");
    for detail in [
        "",
        r#"{"exitCode":null}"#,
        r#"{"exitCode":1}"#,
        r#"{"output":"FullyQualifiedErrorId : UnauthorizedAccess", "exitCode":0}"#,
    ] {
        let mut item = original.clone();
        item.detail = detail.into();
        assert!(paths(&item, "C:/project").is_empty());
    }
    for status in ["running", "failed", "denied"] {
        let mut item = original.clone();
        item.status = status.into();
        assert!(paths(&item, "C:/project").is_empty());
    }
    let mut item = original.clone();
    item.input =
        json!({"server":"mcp", "tool":"example", "command":"Set-Content fake.txt new"}).to_string();
    assert!(paths(&item, "C:/project").is_empty());
    assert!(found(&" ".repeat(MAX_COMMAND_BYTES + 1)).is_empty());
}

#[test]
fn powershell_decodes_codex_escaped_argv_without_treating_payload_as_commands() {
    let script = "powershell.exe -Command {\n$path = Join-Path (Get-Location) 'scripts/中文.txt'\n[IO.File]::WriteAllText($path, \"hello\")\n}";
    let escaped = shlex::try_join([
        r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
        "-Command",
        script,
    ])
    .unwrap();
    assert_eq!(found(&escaped), ["C:/project/scripts/中文.txt"]);
    assert!(
        found("$path='stale.txt'; $path += '.new'; [IO.File]::WriteAllText($path, 'new')")
            .is_empty()
    );
    assert!(found("Set-Content -WhatIf:$true -Path 'dry-run.txt' -Value 'new'").is_empty());
    assert!(
        found(&format!(
            "[IO.File]::WriteAllText({}'file.txt'{}, 'new')",
            "(".repeat(1000),
            ")".repeat(1000)
        ))
        .is_empty()
    );
}

#[test]
fn powershell_bounds_path_variable_storage_without_using_stale_values() {
    let mut variables = BTreeMap::new();
    let mut targets = BTreeSet::new();
    let tokens = tokenize(&format!("$path='{}'", "x".repeat(MAX_PATH_BYTES + 1))).unwrap();
    statement(&tokens, "C:/project", &mut variables, &mut targets);
    assert!(variables.is_empty());
    for index in 0..MAX_PATH_VARIABLES + 10 {
        let tokens = tokenize(&format!("$path{index}='file{index}.txt'")).unwrap();
        statement(&tokens, "C:/project", &mut variables, &mut targets);
    }
    assert_eq!(variables.len(), MAX_PATH_VARIABLES);
    assert!(!variables.contains_key(&format!("$path{}", MAX_PATH_VARIABLES)));
    let tokens = tokenize("$path0 = (Get-Target)").unwrap();
    statement(&tokens, "C:/project", &mut variables, &mut targets);
    assert!(!variables.contains_key("$path0"));
}

#[test]
fn python_here_strings_and_escaped_codex_commands_keep_literal_write_targets() {
    let script = "$OutputEncoding = [System.Text.UTF8Encoding]::new($false); @'\nfrom pathlib import Path\ndef replace(path, old, new):\n    p = Path(path)\n    with p.open('w', encoding='utf-8') as f:\n        f.write(new)\nreplace('src/git.rs', '''old {code}''', '''new {code}''')\np = Path('src/git/branches.rs')\nwith p.open('w') as f:\n    f.write('after')\n'@ | python -\ncargo fmt --all --check";
    let expected = ["C:/project/src/git.rs", "C:/project/src/git/branches.rs"];
    assert_eq!(found(script), expected);
    let escaped = shlex::try_join([
        r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
        "-Command",
        script,
    ])
    .unwrap();
    assert_eq!(found(&escaped), expected);
    assert!(super::super::tools::is_tool_edit(&command(&escaped)));
    assert!(!super::super::tools::is_compact_tool(&command(&escaped)));
}

#[test]
fn failed_python_scripts_expose_only_uncertain_targets_not_successful_edits() {
    let script = "@'\nfrom pathlib import Path\np = Path('partial.txt')\np.write_text('after')\nraise RuntimeError('later validation failed')\n'@ | python -";
    let mut item = command(script);
    item.detail =
        json!({"exitCode":1,"output":"Traceback (most recent call last): later validation failed"})
            .to_string();
    item.status = "failed".into();
    let writes = evidence(&item, "C:/project").unwrap();
    assert!(writes.uncertain);
    assert_eq!(writes.paths[0].replace('\\', "/"), "C:/project/partial.txt");
    assert!(paths(&item, "C:/project").is_empty());
    item.detail = "{}".into();
    assert!(evidence(&item, "C:/project").is_none());
}

#[test]
fn python_examples_dynamic_scripts_and_shell_control_flow_are_not_attributed() {
    for script in [
        "$example = @'\nfrom pathlib import Path\nPath('fake').write_text('x')\n'@",
        "@'\nfrom pathlib import Path\nPath('fake').write_text('x')\n'@ | Write-Output",
        "cd nested; @'\nfrom pathlib import Path\nPath('fake').write_text('x')\n'@ | python -",
        "@\"\nfrom pathlib import Path\nPath('$path').write_text('x')\n\"@ | python -",
        "@'\nfrom pathlib import Path\nPath('fake').write_text('x')\n'@ | python - example.py",
        "Write-Output python -c \"from pathlib import Path; Path('fake').write_text('x')\"",
        "echo python -c \"from pathlib import Path; Path('fake').write_text('x')\"",
    ] {
        assert!(found(script).is_empty(), "{script}");
    }
    assert_eq!(
        found("python -c \"from pathlib import Path; Path('inline.txt').write_text('ok')\""),
        ["C:/project/inline.txt"]
    );
}
