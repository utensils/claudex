pub fn percentile_sorted(sorted: &[i64], p: usize) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = (p * sorted.len()).saturating_sub(1) / 100;
    sorted[idx.min(sorted.len() - 1)] as f64
}

pub fn format_duration(ms: u64) -> String {
    if ms == 0 {
        return "-".to_string();
    }
    let secs = ms / 1000;
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m{}s", secs / 60, secs % 60)
    } else {
        format!("{}h{}m", secs / 3600, (secs % 3600) / 60)
    }
}

/// Normalize harness-specific tool names (e.g. `Bash`, `exec`, `run_command`,
/// `Read`, `read_file`, `view_file`, `mcp__*`) into canonical cross-harness
/// capability families so multi-agent telemetry is directly comparable.
pub fn canonical_tool_name(raw: &str) -> &'static str {
    let lower_full = raw.trim().to_ascii_lowercase();
    // Strip common provider prefixes like `default_api:` or `functions.` case-insensitively.
    let lower = lower_full
        .strip_prefix("default_api:")
        .or_else(|| lower_full.strip_prefix("functions."))
        .unwrap_or(&lower_full);

    if lower.starts_with("mcp__")
        || lower.starts_with("mcp_")
        || lower.starts_with("mcp:")
        || lower.starts_with("mcp.")
    {
        return "mcp";
    }

    match lower {
        "bash" | "exec" | "exec_command" | "run_command" | "run_terminal_cmd" | "terminal"
        | "shell" | "execute_command" | "shell_command" | "command" | "command_status"
        | "send_command_input" | "computer" | "cmd" | "zsh" | "sh" | "pwsh" | "powershell" => {
            "shell"
        }
        "read" | "read_file" | "view_file" | "view_file_outline" | "view_code_item"
        | "open_file" | "cat" | "read_resource" | "file_read" | "readfile" => "read",
        "edit"
        | "edit_file"
        | "multi_edit"
        | "multiedit"
        | "replace_file_content"
        | "multi_replace_file_content"
        | "apply_patch"
        | "str_replace"
        | "str_replace_editor"
        | "str_replace_based_edit_tool"
        | "patch"
        | "notebookedit"
        | "notebook_edit"
        | "insert_edit_into_file"
        | "file_edit"
        | "editfile" => "edit",
        "write" | "write_file" | "write_to_file" | "create_file" | "save_file" | "file_write"
        | "writefile" | "new_file" => "write",
        "grep" | "grep_search" | "glob" | "find" | "find_by_name" | "list_dir" | "ls"
        | "ripgrep" | "rg" | "codebase_search" | "file_search" | "search_files" | "list_files"
        | "ast_grep" | "search" | "find_files" | "directory_tree" => "search",
        "web_search" | "websearch" | "search_web" | "web_fetch" | "webfetch" | "fetch"
        | "read_url_content" | "browser" | "open_browser_url" | "browse" | "http" | "curl" => "web",
        "task" | "agent" | "invoke_subagent" | "subagent" | "send_message" | "delegate"
        | "spawn_agent" | "wait_agent" | "team" | "swarm" | "define_subagent"
        | "manage_subagents" | "run_workflow" => "agent",
        "todowrite" | "todo_write" | "todoread" | "todo_read" | "update_plan" | "update_steps"
        | "task_boundary" | "plan" | "ask_question" | "askuserquestion" => "plan",
        _ => "other",
    }
}

/// Normalize harness-specific stop reasons (`tool_use`/`toolUse`,
/// `end_turn`/`stop`/`stop_sequence`, etc.) into canonical buckets.
pub fn canonical_stop_reason(raw: &str) -> &'static str {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "tool_use" | "tooluse" | "tool_calls" | "toolcalls" | "function_call" | "call_tool" => {
            "tool_use"
        }
        "end_turn" | "endturn" | "stop" | "stop_sequence" | "stopsequence" | "completed"
        | "finish" | "done" => "end_turn",
        "max_tokens" | "maxtokens" | "length" | "max_output_tokens" => "max_tokens",
        "error" | "failed" | "abort" | "aborted" | "cancelled" | "canceled" | "timeout" => "error",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::{canonical_stop_reason, canonical_tool_name, format_duration, percentile_sorted};

    #[test]
    fn percentile_sorted_handles_empty_input() {
        assert_eq!(percentile_sorted(&[], 50), 0.0);
    }

    #[test]
    fn percentile_sorted_returns_expected_cutoffs() {
        let values = [10, 20, 30, 40];
        assert_eq!(percentile_sorted(&values, 50), 20.0);
        assert_eq!(percentile_sorted(&values, 95), 40.0);
    }

    #[test]
    fn duration_formats_compactly() {
        assert_eq!(format_duration(0), "-");
        assert_eq!(format_duration(45_000), "45s");
        assert_eq!(format_duration(90_000), "1m30s");
        assert_eq!(format_duration(3_661_000), "1h1m");
    }

    #[test]
    fn canonical_tool_and_stop_reason_normalize_across_harnesses() {
        assert_eq!(canonical_tool_name("Bash"), "shell");
        assert_eq!(canonical_tool_name("exec"), "shell");
        assert_eq!(canonical_tool_name("default_api:run_command"), "shell");
        assert_eq!(canonical_tool_name("Read"), "read");
        assert_eq!(canonical_tool_name("read_file"), "read");
        assert_eq!(canonical_tool_name("apply_patch"), "edit");
        assert_eq!(canonical_tool_name("write_to_file"), "write");
        assert_eq!(canonical_tool_name("grep_search"), "search");
        assert_eq!(canonical_tool_name("WebFetch"), "web");
        assert_eq!(canonical_tool_name("invoke_subagent"), "agent");
        assert_eq!(canonical_tool_name("TodoWrite"), "plan");
        assert_eq!(canonical_tool_name("mcp__github__list_prs"), "mcp");
        assert_eq!(canonical_tool_name("custom_proprietary_tool"), "other");

        assert_eq!(canonical_stop_reason("toolUse"), "tool_use");
        assert_eq!(canonical_stop_reason("tool_calls"), "tool_use");
        assert_eq!(canonical_stop_reason("stop_sequence"), "end_turn");
        assert_eq!(canonical_stop_reason("length"), "max_tokens");
        assert_eq!(canonical_stop_reason("aborted"), "error");
        assert_eq!(canonical_stop_reason("mystery"), "other");
    }
}
