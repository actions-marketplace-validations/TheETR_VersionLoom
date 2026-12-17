// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! What a project's releases run on, drawn for people to see: the loom card (an SVG where every
//! Minecraft version is a warp thread and every loader a weft thread, each crossing colored by what
//! is known about it), a badge, and the words for release notes and the README table.

use crate::config::{Config, Target};
use crate::model::{tested, ReleaseInfo, TargetState};
use crate::versions;

/// What is known about one target on one Minecraft version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cell {
    /// The jar started on a real server of this version in a test and loaded
    Tested,
    /// A jar was built; no server test ran on this version
    Built,
    /// Carried back by Labs and loaded on a real server of this version
    LabsTested,
    /// Carried back by Labs; no server test ran on this version
    Labs,
    /// The build or its server test failed
    Failed,
    /// No jar
    Missing,
}

impl Cell {
    pub fn of(target: &Target, state: &TargetState, minecraft: &str) -> Cell {
        match state.status.as_str() {
            "built" => {
                let list = tested(&state.values);
                let ran = list.iter().any(|v| v == minecraft || v == "proxy");
                let labs = target.labs.as_ref().is_some_and(|l| l.covers(minecraft));
                match (labs, ran) {
                    (true, true) => Cell::LabsTested,
                    (true, false) => Cell::Labs,
                    (false, true) => Cell::Tested,
                    (false, false) => Cell::Built,
                }
            }
            "failed" => Cell::Failed,
            _ => Cell::Missing,
        }
    }

    pub fn is_tested(self) -> bool {
        matches!(self, Cell::Tested | Cell::LabsTested)
    }

    pub fn has_jar(self) -> bool {
        !matches!(self, Cell::Failed | Cell::Missing)
    }

    /// The README table's mark.
    pub fn mark(self) -> &'static str {
        match self {
            Cell::Tested => "✅",
            Cell::Built => "✓",
            Cell::LabsTested => "✅ Labs",
            Cell::Labs => "✓ Labs",
            Cell::Failed | Cell::Missing => "–",
        }
    }

    fn color(self) -> (&'static str, &'static str) {
        // (fill, edge)
        match self {
            Cell::Tested => ("#3fb950", "#2ea043"),
            Cell::Built => ("#d29922", "#9e6a03"),
            Cell::LabsTested => ("#a371f7", "#8957e5"),
            Cell::Labs => ("#d2a8ff", "#a371f7"),
            Cell::Failed => ("#f85149", "#da3633"),
            Cell::Missing => ("none", "none"),
        }
    }
}

/// Every Minecraft version the current plugin version has a release for, by target.
pub struct Matrix {
    pub name: String,
    pub plugin_version: String,
    /// Oldest first
    pub versions: Vec<String>,
    /// (label, platform) per target, in config order
    pub targets: Vec<(String, String)>,
    /// cells[target][version]
    pub cells: Vec<Vec<Cell>>,
}

impl Matrix {
    pub fn new(config: &Config, releases: &[ReleaseInfo], current: &str) -> Matrix {
        let current_releases: Vec<&ReleaseInfo> = releases.iter().filter(|r| r.plugin_version == current).collect();
        let versions = versions::sort(current_releases.iter().flat_map(|r| r.minecraft_versions.iter()));
        let release_of = |v: &str| current_releases.iter().find(|r| r.minecraft_versions.iter().any(|x| x == v));
        let cells = config
            .targets
            .iter()
            .map(|t| {
                versions
                    .iter()
                    .map(|v| match release_of(v) {
                        Some(r) => Cell::of(t, &r.state(&t.id), v),
                        None => Cell::Missing,
                    })
                    .collect()
            })
            .collect();
        Matrix {
            name: config.name.clone(),
            plugin_version: current.to_string(),
            versions,
            targets: config.targets.iter().map(|t| (t.label.clone(), t.platform.clone())).collect(),
            cells,
        }
    }

    fn count(&self, f: impl Fn(Cell) -> bool) -> usize {
        (0..self.versions.len()).filter(|&i| self.cells.iter().any(|row| f(row[i]))).count()
    }

    /// Minecraft versions with at least one jar.
    pub fn covered(&self) -> usize {
        self.count(Cell::has_jar)
    }

    /// Minecraft versions where at least one jar loaded on a real server.
    pub fn tested(&self) -> usize {
        self.count(Cell::is_tested)
    }

    /// The oldest and newest version with a jar, like "1.8.8–26.2".
    pub fn span(&self) -> String {
        let with: Vec<&String> = self.versions.iter().enumerate().filter(|(i, _)| self.cells.iter().any(|r| r[*i].has_jar())).map(|(_, v)| v).collect();
        versions::span(&with)
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Text width in pixels for the card's and badge's fonts, near enough to lay them out.
fn width(text: &str, size: f64) -> f64 {
    text.chars().map(|c| if c.is_ascii_uppercase() || "mwMW".contains(c) { 0.72 } else if ".,:;|il1 ".contains(c) { 0.34 } else { 0.58 }).sum::<f64>() * size
}

const CELL: f64 = 14.0;
const FONT: &str = "font-family=\"ui-sans-serif,-apple-system,'Segoe UI',Helvetica,Arial,sans-serif\"";

/// The loom card: Minecraft versions run up as warp threads, loaders across as weft threads, and every
/// crossing is a stitch colored by what is known there. Stitches alternate over and under like cloth.
pub fn card(matrix: &Matrix) -> String {
    let cols = matrix.versions.len().max(1);
    let label_w = matrix.targets.iter().map(|(l, _)| width(l, 12.0)).fold(60.0, f64::max) + 28.0;
    let top = 64.0;
    let grid_w = cols as f64 * CELL;
    let grid_h = matrix.targets.len().max(1) as f64 * (CELL + 6.0);
    let families_h = 38.0;
    let legend_y = top + grid_h + families_h + 18.0;
    let legend_w: f64 = [Cell::Tested, Cell::Built, Cell::LabsTested, Cell::Labs, Cell::Failed].iter().map(|c| 33.0 + width(describe(*c), 10.0)).sum();
    let w = (label_w + grid_w + 24.0).max(legend_w + 40.0).max(480.0);
    let h = legend_y + 40.0;
    let mut s = Vec::new();
    s.push(format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}\" height=\"{h:.0}\" viewBox=\"0 0 {w:.0} {h:.0}\" role=\"img\" aria-labelledby=\"title desc\">"));
    s.push(format!(
        "<title id=\"title\">{} v{}: Minecraft compatibility</title><desc id=\"desc\">{} Minecraft versions ({}) have a jar; {} of them loaded on a real server in a test.</desc>",
        escape(&matrix.name),
        escape(&matrix.plugin_version),
        matrix.covered(),
        escape(&matrix.span()),
        matrix.tested()
    ));
    s.push("<defs><pattern id=\"twill\" width=\"6\" height=\"6\" patternUnits=\"userSpaceOnUse\" patternTransform=\"rotate(45)\"><line x1=\"0\" y1=\"0\" x2=\"0\" y2=\"6\" stroke=\"#ffffff\" stroke-opacity=\"0.025\" stroke-width=\"3\"/></pattern></defs>".into());
    s.push(format!("<rect width=\"{w:.0}\" height=\"{h:.0}\" rx=\"12\" fill=\"#0d1117\"/><rect width=\"{w:.0}\" height=\"{h:.0}\" rx=\"12\" fill=\"url(#twill)\" stroke=\"#30363d\"/>"));
    s.push(format!("<g {FONT}>"));
    s.push(format!(
        "<text x=\"20\" y=\"30\" fill=\"#e6edf3\" font-size=\"16\" font-weight=\"600\">{} <tspan fill=\"#8b949e\" font-weight=\"400\">v{}</tspan></text>",
        escape(&matrix.name),
        escape(&matrix.plugin_version)
    ));
    s.push(format!(
        "<text x=\"20\" y=\"48\" fill=\"#8b949e\" font-size=\"11\">Minecraft {} · {} versions with a jar · {} loaded on a real server</text>",
        escape(&matrix.span()),
        matrix.covered(),
        matrix.tested()
    ));
    // Warp threads: one per version, under everything.
    for i in 0..matrix.versions.len() {
        let x = label_w + i as f64 * CELL + CELL / 2.0;
        s.push(format!("<line x1=\"{x:.1}\" y1=\"{:.1}\" x2=\"{x:.1}\" y2=\"{:.1}\" stroke=\"#21262d\" stroke-width=\"2\"/>", top - 6.0, top + grid_h));
    }
    for (row, (label, _)) in matrix.targets.iter().enumerate() {
        let y = top + row as f64 * (CELL + 6.0) + CELL / 2.0;
        s.push(format!("<text x=\"{:.1}\" y=\"{:.1}\" fill=\"#c9d1d9\" font-size=\"12\" text-anchor=\"end\">{}</text>", label_w - 12.0, y + 4.0, escape(label)));
        // Weft thread for this loader.
        s.push(format!("<line x1=\"{label_w:.1}\" y1=\"{y:.1}\" x2=\"{:.1}\" y2=\"{y:.1}\" stroke=\"#30363d\" stroke-width=\"2\"/>", label_w + grid_w));
        for (col, cell) in matrix.cells[row].iter().enumerate() {
            if *cell == Cell::Missing {
                continue;
            }
            let (fill, edge) = cell.color();
            let cx = label_w + col as f64 * CELL + CELL / 2.0;
            let title = format!("{} on Minecraft {}: {}", label, matrix.versions[col], describe(*cell));
            // Over and under: even crossings lie along the weft, odd ones along the warp.
            let (rw, rh) = if (row + col) % 2 == 0 { (CELL - 2.0, CELL - 6.0) } else { (CELL - 6.0, CELL - 2.0) };
            s.push(format!(
                "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{rw:.1}\" height=\"{rh:.1}\" rx=\"{:.1}\" fill=\"{fill}\" stroke=\"{edge}\" stroke-width=\"1\"><title>{}</title></rect>",
                cx - rw / 2.0,
                y - rh / 2.0,
                rw.min(rh) / 2.0,
                escape(&title)
            ));
        }
    }
    // Family labels under the first version of each family.
    let mut last = String::new();
    let mut last_x = f64::MIN;
    for (i, v) in matrix.versions.iter().enumerate() {
        let family = versions::family(v);
        if family == last {
            continue;
        }
        last = family.clone();
        let x = label_w + i as f64 * CELL + CELL / 2.0;
        s.push(format!("<line x1=\"{x:.1}\" y1=\"{:.1}\" x2=\"{x:.1}\" y2=\"{:.1}\" stroke=\"#484f58\" stroke-width=\"1\"/>", top + grid_h, top + grid_h + 5.0));
        if x - last_x < 11.0 {
            continue;
        }
        last_x = x;
        let y = top + grid_h + 12.0;
        s.push(format!("<text transform=\"translate({x:.1} {y:.1}) rotate(-50)\" fill=\"#8b949e\" font-size=\"9\" text-anchor=\"end\">{}</text>", escape(&family)));
    }
    // Legend.
    let mut x = 20.0;
    for cell in [Cell::Tested, Cell::Built, Cell::LabsTested, Cell::Labs, Cell::Failed] {
        let (fill, edge) = cell.color();
        let text = describe(cell);
        s.push(format!("<rect x=\"{x:.1}\" y=\"{:.1}\" width=\"12\" height=\"8\" rx=\"4\" fill=\"{fill}\" stroke=\"{edge}\"/>", legend_y - 8.0));
        s.push(format!("<text x=\"{:.1}\" y=\"{legend_y:.1}\" fill=\"#8b949e\" font-size=\"10\">{}</text>", x + 17.0, escape(text)));
        x += 17.0 + width(text, 10.0) + 16.0;
    }
    s.push(format!("<text x=\"20\" y=\"{:.1}\" fill=\"#6e7681\" font-size=\"9\">Woven by VersionLoom from the project's own releases</text>", legend_y + 20.0));
    s.push("</g></svg>".into());
    s.join("\n") + "\n"
}

fn describe(cell: Cell) -> &'static str {
    match cell {
        Cell::Tested => "loaded on a real server",
        Cell::Built => "built",
        Cell::LabsTested => "Labs, loaded on a real server",
        Cell::Labs => "Labs, built",
        Cell::Failed => "failed",
        Cell::Missing => "no jar",
    }
}

/// A small badge for the README: how many Minecraft versions loaded on a real server.
pub fn badge(matrix: &Matrix) -> String {
    let label = "Minecraft";
    let message = if matrix.tested() > 0 {
        format!("{} · {} server-tested", matrix.span(), matrix.tested())
    } else if matrix.covered() > 0 {
        format!("{} · {} versions", matrix.span(), matrix.covered())
    } else {
        "no release yet".into()
    };
    let color = if matrix.tested() > 0 { "#2ea043" } else if matrix.covered() > 0 { "#9e6a03" } else { "#6e7681" };
    let lw = width(label, 11.0) + 30.0;
    let mw = width(&message, 11.0) + 14.0;
    let w = lw + mw;
    let mut s = Vec::new();
    s.push(format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.0}\" height=\"20\" role=\"img\" aria-label=\"{}: {}\">", label, escape(&message)));
    s.push(format!("<title>{}: {}</title>", label, escape(&message)));
    s.push("<linearGradient id=\"s\" x2=\"0\" y2=\"100%\"><stop offset=\"0\" stop-color=\"#bbb\" stop-opacity=\".1\"/><stop offset=\"1\" stop-opacity=\".1\"/></linearGradient>".into());
    s.push(format!("<clipPath id=\"r\"><rect width=\"{w:.0}\" height=\"20\" rx=\"3\" fill=\"#fff\"/></clipPath>"));
    s.push(format!(
        "<g clip-path=\"url(#r)\"><rect width=\"{lw:.0}\" height=\"20\" fill=\"#24292f\"/><rect x=\"{lw:.0}\" width=\"{mw:.0}\" height=\"20\" fill=\"{color}\"/><rect width=\"{w:.0}\" height=\"20\" fill=\"url(#s)\"/></g>"
    ));
    // A tiny woven square in front of the label.
    s.push("<g transform=\"translate(6 5)\"><rect width=\"4\" height=\"4\" fill=\"#3fb950\"/><rect x=\"5\" width=\"4\" height=\"4\" fill=\"#a371f7\"/><rect y=\"5\" width=\"4\" height=\"4\" fill=\"#a371f7\"/><rect x=\"5\" y=\"5\" width=\"4\" height=\"4\" fill=\"#3fb950\"/></g>".into());
    s.push(format!(
        "<g fill=\"#fff\" text-anchor=\"middle\" font-family=\"Verdana,Geneva,DejaVu Sans,sans-serif\" font-size=\"11\"><text x=\"{:.1}\" y=\"14\">{label}</text><text x=\"{:.1}\" y=\"14\">{}</text></g>",
        18.0 + (lw - 18.0) / 2.0,
        lw + mw / 2.0,
        escape(&message)
    ));
    s.push("</svg>".into());
    s.join("") + "\n"
}

/// The release notes' "Server test" cell for one built target of a release.
pub fn notes_cell(state: &TargetState, minecraft_versions: &[String]) -> String {
    let list: Vec<String> = tested(&state.values).into_iter().filter(|v| v == "proxy" || minecraft_versions.contains(v)).collect();
    if list.iter().any(|v| v == "proxy") {
        return "loaded on a real proxy".into();
    }
    match list.len() {
        0 => "not run".into(),
        n if n == minecraft_versions.len() && n > 1 => format!("loaded on all {n}"),
        _ => format!("loaded on {}", versions::human_list(&list)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::parse_str;
    use std::path::Path;

    fn config() -> Config {
        parse_str(
            r#"
name = "Demo"
[version]
value = "1.0.0"
[minecraft]
minimum = "1.20.1"
[[target]]
id = "paper"
platform = "paper"
build = "once"
jdk = 21
command = "make"
artifact = "*.jar"
label = "Paper"
[[target]]
id = "fabric"
platform = "fabric"
build = "per-version"
jdk = 21
command = "make"
artifact = "*.jar"
label = "Fabric"
minimum = "1.20.1"
[target.labs]
from = "1.21"
"#,
            Path::new("."),
        )
        .unwrap()
    }

    fn release(versions: &[&str], paper: &str, fabric: Option<&str>) -> ReleaseInfo {
        let mut info = ReleaseInfo { plugin_version: "1.0.0".into(), minecraft_versions: versions.iter().map(|v| v.to_string()).collect(), ..Default::default() };
        let mut p = TargetState { status: "built".into(), ..Default::default() };
        if !paper.is_empty() {
            p.values.insert("tested".into(), paper.into());
        }
        info.targets.insert("paper".into(), p);
        let mut f = TargetState { status: if fabric.is_some() { "built".into() } else { "failed".into() }, ..Default::default() };
        if let Some(t) = fabric.filter(|t| !t.is_empty()) {
            f.values.insert("tested".into(), t.into());
        }
        info.targets.insert("fabric".into(), f);
        info
    }

    #[test]
    fn cells_say_what_is_known() {
        let c = config();
        let releases = vec![release(&["1.20.1", "1.20.4"], "1.20.1", Some("1.20.1")), release(&["1.21"], "1.21", Some("")), release(&["1.21.1"], "", None)];
        let m = Matrix::new(&c, &releases, "1.0.0");
        assert_eq!(m.versions, ["1.20.1", "1.20.4", "1.21", "1.21.1"]);
        assert_eq!(m.cells[0], [Cell::Tested, Cell::Built, Cell::Tested, Cell::Built]);
        assert_eq!(m.cells[1], [Cell::LabsTested, Cell::Labs, Cell::Built, Cell::Failed]);
        assert_eq!((m.covered(), m.tested(), m.span()), (4, 2, "1.20.1–1.21.1".to_string()));
        let svg = card(&m);
        assert!(svg.starts_with("<svg") && svg.trim_end().ends_with("</svg>"));
        assert!(svg.contains("Fabric on Minecraft 1.20.1: Labs, loaded on a real server"));
        assert!(badge(&m).contains("1.20.1–1.21.1 · 2 server-tested"));
        assert_eq!(notes_cell(&releases[0].state("paper"), &releases[0].minecraft_versions), "loaded on 1.20.1");
        assert_eq!(notes_cell(&releases[1].state("fabric"), &releases[1].minecraft_versions), "not run");
    }
}

#[cfg(test)]
mod preview {
    use super::*;

    /// cargo test --lib compat::preview -- --ignored writes a sample card to /tmp for a look.
    #[test]
    #[ignore]
    fn write_a_sample_card() {
        let all = [
            "1.8.8", "1.9.4", "1.10.2", "1.11.2", "1.12.2", "1.13.2", "1.14.4", "1.15.2", "1.16.5", "1.17.1", "1.18.2", "1.19.4", "1.20.1", "1.20.2",
            "1.20.4", "1.20.6", "1.21", "1.21.1", "1.21.3", "1.21.4", "1.21.5", "1.21.8", "1.21.10", "1.21.11", "26.1", "26.1.1", "26.2",
        ];
        let versions: Vec<String> = all.iter().map(|v| v.to_string()).collect();
        let k = |v: &str| versions::key(v);
        let paper: Vec<Cell> = all.iter().map(|v| if k(v) <= k("1.12.2") { Cell::LabsTested } else if *v == "1.13.2" { Cell::Built } else { Cell::Tested }).collect();
        let fabric: Vec<Cell> = all
            .iter()
            .map(|v| if k(v) < k("1.14.4") { Cell::Missing } else if k(v) < k("1.18.2") { Cell::Tested } else if k(v) < k("1.21.1") { if *v == "1.20.2" { Cell::Labs } else { Cell::LabsTested } } else if *v == "1.21.5" { Cell::Failed } else { Cell::Tested })
            .collect();
        let forge: Vec<Cell> = all.iter().map(|v| if k(v) >= k("1.20.1") && k(v) < k("26.1") { Cell::Built } else { Cell::Missing }).collect();
        let m = Matrix {
            name: "ExampleMod".into(),
            plugin_version: "2.0.0".into(),
            versions,
            targets: vec![("Paper".into(), "paper".into()), ("Fabric".into(), "fabric".into()), ("NeoForge".into(), "neoforge".into())],
            cells: vec![paper, fabric, forge],
        };
        std::fs::write("/tmp/card.svg", card(&m)).unwrap();
        std::fs::write("/tmp/badge.svg", badge(&m)).unwrap();
    }
}
