// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! Telling a Discord channel about new releases, once per run.

use std::time::Duration;

use serde_json::{json, Value};

use crate::config::{render, values, Discord};
use crate::{fail, Result};

/// Discord refuses longer messages.
const LIMIT: usize = 2000;
/// Releases listed by name; the rest are counted.
const LISTED: usize = 10;

/// The webhook message for the releases one run created, or None when it created none.
pub fn message(discord: &Discord, name: &str, version: &str, repository: &str, created: &[(String, String)]) -> Result<Option<Value>> {
    if created.is_empty() {
        return Ok(None);
    }
    let count = created.len().to_string();
    let first = render(&discord.text, &values(&[("name", name), ("version", version), ("count", &count)]), "announce.discord.text")?;
    let mut lines = vec![first, String::new()];
    for (tag, title) in created.iter().take(LISTED) {
        lines.push(format!("- [{}](<https://github.com/{repository}/releases/tag/{tag}>)", title.replace(['[', ']'], "")));
    }
    if created.len() > LISTED {
        lines.push(format!("- and {} more on the [releases page](<https://github.com/{repository}/releases>)", created.len() - LISTED));
    }
    let mut content = lines.join("\n");
    if content.chars().count() > LIMIT {
        content = content.chars().take(LIMIT - 1).collect::<String>() + "…";
    }
    let mentions = if discord.ping { json!({"parse": ["roles", "users"]}) } else { json!({"parse": []}) };
    let mut payload = json!({"content": content, "allowed_mentions": mentions});
    if !discord.username.is_empty() {
        payload["username"] = json!(discord.username);
    }
    Ok(Some(payload))
}

/// Post the message to the webhook in DISCORD_WEBHOOK_URL.
pub fn send(url: &str, payload: &Value) -> Result<()> {
    if !url.starts_with("https://") {
        return Err(fail!("DISCORD_WEBHOOK_URL must be an https:// address"));
    }
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(30)).build();
    match agent.post(url).set("Content-Type", "application/json").send_string(&payload.to_string()) {
        Ok(_) => Ok(()),
        Err(ureq::Error::Status(code, response)) => {
            let text = response.into_string().unwrap_or_default();
            Err(fail!("Discord answered {code}: {}", text.chars().take(200).collect::<String>()))
        }
        // The address holds the webhook's secret, so it is not repeated in the error.
        Err(_) => Err(fail!("could not reach Discord")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn discord() -> Discord {
        Discord { text: "**{{name}} v{{version}}** is out ({{count}} releases).".into(), ping: false, username: String::new() }
    }

    #[test]
    fn lists_releases_and_mentions_nobody() {
        let created: Vec<(String, String)> = (0..12).map(|i| (format!("v1.2.0-mc1.{i}"), format!("Example v1.2.0, MC 1.{i}"))).collect();
        let m = message(&discord(), "Example", "1.2.0", "me/example", &created).unwrap().unwrap();
        let content = m["content"].as_str().unwrap();
        assert!(content.starts_with("**Example v1.2.0** is out (12 releases).\n\n- [Example v1.2.0, MC 1.0](<https://github.com/me/example/releases/tag/v1.2.0-mc1.0>)"));
        assert!(content.ends_with("- and 2 more on the [releases page](<https://github.com/me/example/releases>)"));
        assert_eq!(m["allowed_mentions"]["parse"], json!([]));
        assert!(m.get("username").is_none());
        assert!(message(&discord(), "Example", "1.2.0", "me/example", &[]).unwrap().is_none());
        assert!(send("http://example.com/hook", &m).is_err());
    }
}
