// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! Network side: Mojang, Paper, Fabric, Quilt, NeoForge, Forge and Modrinth. Only reads.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;
use std::time::Duration;

use serde_json::Value;

use crate::platforms::{self, Catalog, Release};
use crate::{fail, time, Error, Result};

pub const USER_AGENT: &str = concat!("VersionLoom/", env!("CARGO_PKG_VERSION"), " (+https://github.com/TheETR/VersionLoom)");
pub const MOJANG_MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const PAPER_PROJECT: &str = "https://fill.papermc.io/v3/projects/paper";
const FOLIA_PROJECT: &str = "https://fill.papermc.io/v3/projects/folia";
const YARN: &str = "https://meta.fabricmc.net/v2/versions/yarn";
const FABRIC_API_MAVEN: &str = "https://maven.fabricmc.net/net/fabricmc/fabric-api/fabric-api/maven-metadata.xml";
const FABRIC_API_MODRINTH: &str = "https://api.modrinth.com/v2/project/fabric-api/version";
const FABRIC_LOADERS: &str = "https://meta.fabricmc.net/v2/versions/loader";
const FABRIC_GAMES: &str = "https://meta.fabricmc.net/v2/versions/game";
const NEOFORGE_MAVEN: &str = "https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml";
const FORGE_PROMOTIONS: &str = "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json";
const QUILT_GAMES: &str = "https://meta.quiltmc.org/v3/versions/game";
const QUILT_LOADERS: &str = "https://meta.quiltmc.org/v3/versions/loader";

fn agent(timeout: u64) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(30))
        .timeout(Duration::from_secs(timeout))
        .try_proxy_from_env(true)
        .user_agent(USER_AGENT)
        .build()
}

/// One HTTP call with retries on network errors and 5xx/429. Other 4xx fail at once.
pub fn request(method: &str, url: &str, headers: &[(&str, &str)], body: Option<&[u8]>, timeout: u64) -> Result<Vec<u8>> {
    request_tries(method, url, headers, body, timeout, 4)
}

/// Like request, with a set number of tries. Uploads use one: a retried upload could land twice.
pub fn request_tries(method: &str, url: &str, headers: &[(&str, &str)], body: Option<&[u8]>, timeout: u64, attempts: u32) -> Result<Vec<u8>> {
    let agent = agent(timeout);
    let mut last = String::new();
    let mut last_status = None;
    for attempt in 0..attempts {
        let mut req = agent.request(method, url);
        for (k, v) in headers {
            req = req.set(k, v);
        }
        let answer = match body {
            Some(data) => req.send_bytes(data),
            None => req.call(),
        };
        match answer {
            Ok(response) => {
                let mut out = Vec::new();
                response.into_reader().take(1 << 31).read_to_end(&mut out)?;
                return Ok(out);
            }
            Err(ureq::Error::Status(code, response)) => {
                let text: String = response.into_string().unwrap_or_default().chars().take(500).collect();
                if code < 500 && code != 429 {
                    return Err(Error::Http { url: url.into(), status: Some(code), message: text });
                }
                last = text;
                last_status = Some(code);
            }
            Err(error) => last = error.to_string(),
        }
        if attempt + 1 < attempts {
            std::thread::sleep(Duration::from_secs(1 << attempt));
        }
    }
    Err(Error::Http { url: url.into(), status: last_status, message: format!("failed after {attempts} tries: {last}") })
}

pub fn get_json(url: &str) -> Result<Value> {
    Ok(serde_json::from_slice(&request("GET", url, &[], None, 120)?)?)
}

/// What Mojang, Paper and Fabric publish today. Each source is asked at most once, and only when needed.
#[derive(Default)]
pub struct LiveCatalog {
    pub requests: usize,
    paper_versions: Option<BTreeSet<String>>,
    paper_builds: HashMap<String, bool>,
    maven: Option<Vec<String>>,
    modrinth: Option<BTreeMap<String, Vec<String>>>,
    games: Option<BTreeSet<String>>,
    loader: Option<String>,
    java: HashMap<String, u32>,
    neoforge: Option<BTreeMap<String, (String, bool)>>,
    forge: Option<BTreeMap<String, String>>,
    quilt_games: Option<BTreeSet<String>>,
    quilt_loader: Option<String>,
    folia_versions: Option<BTreeSet<String>>,
    folia_builds: HashMap<String, bool>,
    yarn: HashMap<String, Option<String>>,
}

impl LiveCatalog {
    pub fn new() -> Self {
        Self::default()
    }

    fn get(&mut self, url: &str) -> Result<Value> {
        self.requests += 1;
        get_json(url)
    }

    pub fn minecraft(&mut self) -> Result<Vec<Release>> {
        Ok(platforms::minecraft_releases(&self.get(MOJANG_MANIFEST)?, time::now()))
    }

    pub fn java(&mut self, details_url: &str) -> Result<u32> {
        if let Some(v) = self.java.get(details_url) {
            return Ok(*v);
        }
        let details = self.get(details_url)?;
        let v = details["javaVersion"]["majorVersion"].as_u64().unwrap_or(8) as u32;
        self.java.insert(details_url.to_string(), v);
        Ok(v)
    }
}

impl Catalog for LiveCatalog {
    fn paper_available(&mut self, minecraft: &str) -> Result<bool> {
        if self.paper_versions.is_none() {
            let project = self.get(PAPER_PROJECT)?;
            self.paper_versions = Some(platforms::paper_version_list(&project));
        }
        if !self.paper_versions.as_ref().unwrap().contains(minecraft) {
            return Ok(false);
        }
        if let Some(v) = self.paper_builds.get(minecraft) {
            return Ok(*v);
        }
        let builds = match self.get(&format!("{PAPER_PROJECT}/versions/{minecraft}/builds")) {
            Ok(b) => b,
            Err(e) if e.status() == Some(404) => Value::Array(vec![]),
            Err(e) => return Err(e),
        };
        let has = builds.as_array().is_some_and(|b| !b.is_empty());
        self.paper_builds.insert(minecraft.to_string(), has);
        Ok(has)
    }

    fn fabric_game(&mut self, minecraft: &str) -> Result<bool> {
        if self.games.is_none() {
            let games = self.get(FABRIC_GAMES)?;
            self.games = Some(
                games.as_array().into_iter().flatten().filter_map(|g| g["version"].as_str().map(String::from)).collect(),
            );
        }
        Ok(self.games.as_ref().unwrap().contains(minecraft))
    }

    fn fabric_loader(&mut self) -> Result<String> {
        if self.loader.is_none() {
            let list = self.get(FABRIC_LOADERS)?;
            self.loader = Some(platforms::stable_loader(&list).ok_or_else(|| fail!("Fabric lists no loader"))?);
        }
        Ok(self.loader.clone().unwrap())
    }

    fn fabric_api(&mut self, minecraft: &str) -> Result<Option<String>> {
        if self.maven.is_none() {
            self.requests += 1;
            let xml = String::from_utf8_lossy(&request("GET", FABRIC_API_MAVEN, &[], None, 120)?).to_string();
            self.maven = Some(platforms::maven_versions(&xml));
        }
        let empty = BTreeMap::new();
        if let Some(found) = platforms::fabric_api_for(minecraft, self.maven.as_ref().unwrap(), &empty) {
            return Ok(Some(found));
        }
        if self.modrinth.is_none() {
            // Only needed for a few old versions; go on without it.
            self.modrinth = Some(match self.get(FABRIC_API_MODRINTH) {
                Ok(v) => platforms::modrinth_index(&v),
                Err(e) => {
                    println!("Could not read Fabric API versions from Modrinth: {e}");
                    BTreeMap::new()
                }
            });
        }
        Ok(platforms::fabric_api_for(minecraft, self.maven.as_ref().unwrap(), self.modrinth.as_ref().unwrap()))
    }

    fn neoforge(&mut self, minecraft: &str) -> Result<Option<(String, bool)>> {
        if self.neoforge.is_none() {
            self.requests += 1;
            let xml = String::from_utf8_lossy(&request("GET", NEOFORGE_MAVEN, &[], None, 120)?).to_string();
            self.neoforge = Some(platforms::neoforge_index(&platforms::maven_versions(&xml)));
        }
        Ok(self.neoforge.as_ref().unwrap().get(minecraft).cloned())
    }

    fn forge(&mut self, minecraft: &str) -> Result<Option<String>> {
        if self.forge.is_none() {
            let promotions = self.get(FORGE_PROMOTIONS)?;
            self.forge = Some(platforms::forge_index(&promotions));
        }
        Ok(self.forge.as_ref().unwrap().get(minecraft).cloned())
    }

    fn quilt_game(&mut self, minecraft: &str) -> Result<bool> {
        if self.quilt_games.is_none() {
            let games = self.get(QUILT_GAMES)?;
            self.quilt_games = Some(
                games.as_array().into_iter().flatten().filter_map(|g| g["version"].as_str().map(String::from)).collect(),
            );
        }
        Ok(self.quilt_games.as_ref().unwrap().contains(minecraft))
    }

    fn quilt_loader(&mut self) -> Result<String> {
        if self.quilt_loader.is_none() {
            let list = self.get(QUILT_LOADERS)?;
            self.quilt_loader = Some(platforms::quilt_loader_pick(&list).ok_or_else(|| fail!("Quilt lists no loader"))?);
        }
        Ok(self.quilt_loader.clone().unwrap())
    }

    fn folia_available(&mut self, minecraft: &str) -> Result<bool> {
        if self.folia_versions.is_none() {
            let project = self.get(FOLIA_PROJECT)?;
            self.folia_versions = Some(platforms::paper_version_list(&project));
        }
        if !self.folia_versions.as_ref().unwrap().contains(minecraft) {
            return Ok(false);
        }
        if let Some(v) = self.folia_builds.get(minecraft) {
            return Ok(*v);
        }
        let builds = match self.get(&format!("{FOLIA_PROJECT}/versions/{minecraft}/builds")) {
            Ok(b) => b,
            Err(e) if e.status() == Some(404) => Value::Array(vec![]),
            Err(e) => return Err(e),
        };
        let has = builds.as_array().is_some_and(|b| !b.is_empty());
        self.folia_builds.insert(minecraft.to_string(), has);
        Ok(has)
    }

    fn yarn(&mut self, minecraft: &str) -> Result<Option<String>> {
        if let Some(v) = self.yarn.get(minecraft) {
            return Ok(v.clone());
        }
        let list = match self.get(&format!("{YARN}/{minecraft}")) {
            Ok(l) => l,
            Err(e) if e.status() == Some(404) => Value::Array(vec![]),
            Err(e) => return Err(e),
        };
        let found = platforms::yarn_pick(&list);
        self.yarn.insert(minecraft.to_string(), found.clone());
        Ok(found)
    }
}
