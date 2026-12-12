//! Unit tests for the skill templates: per-flavor frontmatter, the idempotency
//! markers, agent guardrails, and the plugin manifest.

use scriber_cli::skill::templates::{self, Flavor};

const CL: &str = "- `scriber sessions` — Browse and filter coding sessions";

#[test]
fn claude_code_frontmatter_has_allowed_tools_and_hint() {
    let md = templates::skill_md(Flavor::ClaudeCode, CL);
    assert!(md.starts_with("---\nname: scriber\n"));
    assert!(md.contains("allowed-tools: Bash(scriber:*)"));
    assert!(md.contains("argument-hint:"));
    assert!(md.contains("license: MIT"));
    assert!(md.contains(CL), "body carries the command list");
    assert!(md.contains("Agent Guardrails"));
    assert!(md.contains("21 coding-agent harnesses"));
}

#[test]
fn agent_skills_frontmatter_is_minimal() {
    let md = templates::skill_md(Flavor::AgentSkills, CL);
    assert!(md.contains("name: scriber"));
    assert!(md.contains("description:"));
    assert!(!md.contains("allowed-tools"));
    assert!(!md.contains("argument-hint"));
}

#[test]
fn pi_frontmatter_has_allowed_tools_without_hint() {
    let md = templates::skill_md(Flavor::Pi, CL);
    assert!(md.contains("allowed-tools: Bash(scriber:*)"));
    assert!(!md.contains("argument-hint"));
}

#[test]
fn openclaw_frontmatter_is_agent_skills_compatible() {
    let md = templates::skill_md(Flavor::OpenClaw, CL);
    assert!(md.contains("name: scriber"));
    assert!(md.contains("OpenClaw"));
    assert!(md.contains("Antigravity"));
    assert!(md.contains("Cursor"));
    assert!(md.contains("Never run `scriber watch`"));
    assert!(!md.contains("allowed-tools"));
    assert!(!md.contains("argument-hint"));
}

#[test]
fn agents_block_is_wrapped_in_idempotency_markers() {
    let block = templates::agents_block(CL);
    assert!(block.starts_with(templates::AGENTS_START));
    assert!(block.trim_end().ends_with(templates::AGENTS_END));
    assert!(block.contains(CL));
}

#[test]
fn plugin_json_is_valid_and_versioned() {
    let manifest: serde_json::Value =
        serde_json::from_str(&templates::plugin_json()).expect("valid JSON manifest");
    assert_eq!(manifest["name"], "scriber");
    assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
    assert!(
        manifest["description"]
            .as_str()
            .unwrap()
            .contains("scriber")
    );
}
