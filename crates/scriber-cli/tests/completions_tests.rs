use std::process::Command;

fn scriber() -> Command {
    Command::new(env!("CARGO_BIN_EXE_scriber"))
}

fn dynamic_completions(shell: &str, index: &str, words: &[&str]) -> String {
    let output = scriber()
        .env("COMPLETE", shell)
        .env("_CLAP_COMPLETE_INDEX", index)
        .args(["--"])
        .args(words)
        .output()
        .expect("run dynamic completion");
    assert!(output.status.success(), "completion failed: {output:?}");
    String::from_utf8(output.stdout).expect("utf8 stdout")
}

#[test]
fn dynamic_root_completions_include_sessions() {
    let stdout = dynamic_completions("bash", "1", &["scriber", ""]);
    assert!(
        stdout.lines().any(|line| line == "sessions"),
        "root completions should include sessions, got: {stdout}"
    );
}

#[test]
fn dynamic_root_completions_include_skills() {
    let stdout = dynamic_completions("bash", "1", &["scriber", ""]);
    assert!(
        stdout.lines().any(|line| line == "skills"),
        "root completions should include skills, got: {stdout}"
    );
}

#[test]
fn dynamic_cost_completions_include_provider_flag() {
    let stdout = dynamic_completions("bash", "2", &["scriber", "cost", "--"]);
    assert!(
        stdout.lines().any(|line| line.starts_with("--provider")),
        "cost completions should include --provider, got: {stdout}"
    );
}

#[test]
fn dynamic_cost_completions_include_json_flag() {
    let stdout = dynamic_completions("bash", "2", &["scriber", "cost", "--"]);
    assert!(
        stdout.lines().any(|line| line.starts_with("--json")),
        "cost completions should include --json, got: {stdout}"
    );
}

#[test]
fn completions_bash_outputs_script() {
    let output = scriber()
        .args(["completions", "bash"])
        .output()
        .expect("run scriber completions bash");
    assert!(output.status.success(), "command failed: {output:?}");
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    assert!(
        stdout.contains("COMPREPLY") || stdout.contains("complete"),
        "bash completions should contain COMPREPLY or complete, got: {stdout}"
    );
}

#[test]
fn completions_zsh_outputs_script() {
    let output = scriber()
        .args(["completions", "zsh"])
        .output()
        .expect("run scriber completions zsh");
    assert!(output.status.success(), "command failed: {output:?}");
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    assert!(!stdout.is_empty(), "zsh completions should not be empty");
    assert!(
        stdout.contains("#compdef scriber"),
        "zsh completions should start with #compdef scriber, got: {stdout}"
    );
}

#[test]
fn completions_fish_outputs_script() {
    let output = scriber()
        .args(["completions", "fish"])
        .output()
        .expect("run scriber completions fish");
    assert!(output.status.success(), "command failed: {output:?}");
    let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
    assert!(!stdout.is_empty(), "fish completions should not be empty");
}

#[test]
fn dynamic_root_completions_include_core_commands() {
    let stdout = dynamic_completions("bash", "1", &["scriber", ""]);
    for cmd in [
        "projects", "sessions", "show", "search", "cost", "stats", "export", "sync", "skills",
    ] {
        assert!(
            stdout.lines().any(|line| line == cmd),
            "root completions should include {cmd}, got: {stdout}"
        );
    }
}

#[test]
fn completions_elvish_and_powershell_output_scripts() {
    for shell in ["elvish", "powershell"] {
        let output = scriber()
            .args(["completions", shell])
            .output()
            .expect("run scriber completions");
        assert!(output.status.success(), "{shell} failed: {output:?}");
        let stdout = String::from_utf8(output.stdout).expect("utf8 stdout");
        assert!(
            !stdout.is_empty(),
            "{shell} completions should not be empty"
        );
    }
}

#[test]
fn completions_unknown_shell_errors() {
    let output = scriber()
        .args(["completions", "tcsh"])
        .output()
        .expect("run scriber completions tcsh");
    assert!(!output.status.success(), "unknown shell should fail");
    let stderr = String::from_utf8(output.stderr).expect("utf8 stderr");
    assert!(
        stderr.contains("invalid value 'tcsh'"),
        "stderr should mention invalid shell, got: {stderr}"
    );
    assert!(
        stderr.contains("bash, zsh, fish, elvish, powershell"),
        "stderr should list supported shells, got: {stderr}"
    );
}
