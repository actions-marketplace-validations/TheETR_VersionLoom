// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! A table of supported Minecraft versions, kept up to date between two marker comments in a
//! Markdown file such as the README.

use crate::compat::Cell;
use crate::config::Config;
use crate::model::ReleaseInfo;
use crate::versions;

pub const START: &str = "<!-- versionloom:compatibility -->";
pub const END: &str = "<!-- /versionloom:compatibility -->";

fn link_tag(tag: &str) -> String {
    tag.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// The table for the current plugin version: one row per Minecraft version, newest first, a column
/// per target and a link to the release that holds the files. With [table] card set, the loom card
/// goes above it.
pub fn render(config: &Config, releases: &[ReleaseInfo], repository: &str, current: &str, credit: bool) -> String {
    let mut rows: Vec<(String, &ReleaseInfo)> = releases
        .iter()
        .filter(|r| r.plugin_version == current)
        .flat_map(|r| r.minecraft_versions.iter().map(move |v| (v.clone(), r)))
        .collect();
    rows.sort_by(|a, b| versions::cmp(&b.0, &a.0));
    let mut out = Vec::new();
    if rows.is_empty() {
        out.push(format!("No release of {} v{current} yet.", config.name));
    } else {
        if let Some(card) = config.table.as_ref().map(|t| (t, &t.card)).filter(|(_, c)| !c.is_empty()) {
            out.push(format!("![{} on each Minecraft version and loader]({})", config.name, relative(&card.0.file, card.1)));
            out.push(String::new());
        }
        let mut header = vec!["Minecraft".to_string()];
        header.extend(config.targets.iter().map(|t| t.label.replace('|', "/")));
        header.push("Download".into());
        out.push(format!("| {} |", header.join(" | ")));
        out.push(format!("|{}", " --- |".repeat(header.len())));
        let mut labs = false;
        for (v, info) in rows {
            let mut cells = vec![v.clone()];
            for t in &config.targets {
                let cell = Cell::of(t, &info.state(&t.id), &v);
                labs |= matches!(cell, Cell::Labs | Cell::LabsTested);
                cells.push(cell.mark().into());
            }
            cells.push(format!("[{}](https://github.com/{repository}/releases/tag/{})", info.tag, link_tag(&info.tag)));
            out.push(format!("| {} |", cells.join(" | ")));
        }
        out.push(String::new());
        let mut legend = "✅ loaded on a real server in a test · ✓ built".to_string();
        if labs {
            legend.push_str(" · Labs: carried back to this version by [VersionLoom Labs](https://github.com/TheETR/VersionLoom/blob/main/docs/labs.md)");
        }
        out.push(format!("<sub>{legend}</sub>"));
    }
    if credit {
        out.push(String::new());
        out.push("<sub>Kept up to date by [VersionLoom](https://github.com/TheETR/VersionLoom).</sub>".into());
    }
    out.join("\n")
}

/// A repository path as seen from a Markdown file elsewhere in the repository.
pub fn relative(from_file: &str, path: &str) -> String {
    let depth = from_file.matches('/').count();
    format!("{}{path}", "../".repeat(depth))
}

/// The file with the table put between the markers, or None if the markers are not there.
pub fn replace(text: &str, table: &str) -> Option<String> {
    let start = text.find(START)? + START.len();
    let end = start + text[start..].find(END)?;
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let table = table.replace('\n', newline);
    Some(format!("{}{newline}{newline}{table}{newline}{newline}{}", &text[..start], &text[end..]))
}
