//! Account metadata takes precedence over Clanker's family-level fallbacks.
use super::*;
pub(super) fn levels(target: &str, info: &V) -> Vec<String> {
    let mut result = vec!["default".to_owned()];
    if let Some(levels) = info["supported_reasoning_levels"].as_array() {
        for level in levels
            .iter()
            .filter_map(|v| v["effort"].as_str().or_else(|| v.as_str()))
        {
            if !result.iter().any(|s| s == level) {
                result.push(level.into())
            }
        }
        return result;
    }
    let (provider, name) = target.split_once(':').unwrap_or(("openai", target));
    let name = name.to_ascii_lowercase();
    let normalized = name.replace('.', "-");
    let baseline = "low medium high";
    let extended = "low medium high xhigh max";
    let model = if name.len() > 11
        && name.as_bytes()[name.len() - 11..]
            .iter()
            .zip(b"-0000-00-00")
            .all(|(&c, &e)| {
                if e == b'-' {
                    c == e
                } else {
                    c.is_ascii_digit()
                }
            }) {
        &name[..name.len() - 11]
    } else {
        &name
    };
    let any = |patterns: &[&str]| patterns.iter().any(|s| normalized.contains(s));
    let supported = match provider {
        "anthropic" | "copilot" if normalized.contains("claude") => {
            if any(&[
                "opus-4-7", "opus-4-8", "opus-5", "sonnet-5", "haiku-5", "fable-5", "mythos-5",
            ]) {
                extended
            } else if any(&["opus-4-6", "sonnet-4-6"]) {
                "low medium high max"
            } else if provider == "copilot" || any(&["opus-4-5", "3-7-sonnet"]) {
                baseline
            } else {
                ""
            }
        }
        "anthropic" => baseline,
        "antigravity" if any(&["thinking", "flash-tiered", "gemini-2", "gemini-3", "claude"]) => {
            extended
        }
        "antigravity" => "",
        "ollama"
            if any(&[
                "r1", "reason", "think", "qwq", "deepseek", "qwen2-5", "qwen3",
            ]) =>
        {
            baseline
        }
        "ollama" => "",
        _ => match model {
            "gpt-6-astra" | "gpt-6.1-sol" => extended,
            "gpt-5" | "gpt-5-mini" | "gpt-5-nano" => "minimal low medium high",
            "gpt-5.1" => "none low medium high",
            "gpt-5.2" | "gpt-5.3" | "gpt-5.4" | "gpt-5.5" => "none low medium high xhigh",
            "gpt-5.2-codex" | "gpt-5.3-codex" | "gpt-5.1-codex-max" => "low medium high xhigh",
            "o1" | "o3" | "o3-pro" | "o3-mini" | "o4-mini" | "gpt-5-codex" | "gpt-5.1-codex"
            | "gpt-5.1-codex-mini" => baseline,
            "gpt-5-pro" => "high",
            "gpt-5.2-pro" => "medium high xhigh",
            _ if model.starts_with("gpt-")
                || model.starts_with("chatgpt-")
                || model.starts_with("text-") =>
            {
                ""
            }
            _ if provider == "copilot" => baseline,
            _ => "none minimal low medium high xhigh max",
        },
    };
    result.extend(supported.split_whitespace().map(String::from));
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn account_and_provider_efforts() {
        let info = json!({"supported_reasoning_levels":[{"effort":"high"},"max"]});
        assert_eq!(levels("chatgpt:gpt-5.2", &info), ["default", "high", "max"]);
        assert_eq!(levels("openai:gpt-4.1", &V::Null), ["default"]);
        assert_eq!(
            levels("openai:gpt-5.2-pro", &V::Null),
            ["default", "medium", "high", "xhigh"]
        );
        assert!(levels("anthropic:claude-sonnet-4-6", &V::Null).contains(&"max".into()));
    }
}
