//! The command line the protocol needs.

/// The arguments that put Claude Code in the stdio stream-json mode this
/// adapter speaks. Everything else (model, tools, settings, MCP
/// configuration) is the caller's choice and goes in `extra`.
pub const PROTOCOL_ARGS: &[&str] = &[
    "-p",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
];

/// `program`, the [`PROTOCOL_ARGS`], `--permission-prompt-tool stdio` when
/// `permission_prompts` is set (Claude Code then asks the caller with
/// `can_use_tool`), then `extra`.
pub fn claude_argv(program: &str, permission_prompts: bool, extra: &[String]) -> Vec<String> {
    let mut argv = vec![program.to_string()];
    argv.extend(PROTOCOL_ARGS.iter().map(|s| s.to_string()));
    if permission_prompts {
        argv.extend(["--permission-prompt-tool".into(), "stdio".into()]);
    }
    argv.extend(extra.iter().cloned());
    argv
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_arguments_come_first() {
        let argv = claude_argv("/bin/claude", true, &["--model".into(), "m".into()]);
        assert_eq!(
            argv.join(" "),
            "/bin/claude -p --input-format stream-json --output-format stream-json --verbose \
             --permission-prompt-tool stdio --model m"
        );
        assert_eq!(claude_argv("c", false, &[]).len(), 7);
    }
}
