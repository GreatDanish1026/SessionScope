//! Game artwork: a portrait cover, a wide hero banner and a logo per game,
//! copied into `<data>/art/<game id>/` so the UI serves them locally.
//!
//! Where art comes from, in order:
//! 1. Steam's own cache (`<Steam>/appcache/librarycache/<appid>/…`), offline,
//!    for Steam games and for other games matched to a Steam app id;
//! 2. if allowed (Settings, on by default), Steam's public store API: the
//!    app's asset list (`IStoreBrowseService/GetItems`, which knows the hashed
//!    paths newer games use) and, for games from other stores, a name search
//!    (`storesearch`) to find the Steam app id. Only game names and app ids
//!    are sent; each game is looked up once and the result is kept.
//! Games with no match get a generated tile in the UI.
//!
//! Covers come from the store first when downloads are allowed: Steam's cache
//! keeps only the 300x450 capsule (always on Linux), the store also has it at
//! 600x900 (`_2x`). Covers saved before that are upgraded once.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::{params, Connection};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Listener, Manager};

use crate::applog::AppLog;
use crate::{db, games, library};

const CDN: &str = "https://shared.fastly.steamstatic.com/store_item_assets/";
/// Setting: covers saved before 600x900 ones were preferred have been upgraded.
const COVERS_2X_DONE: &str = "art_covers_2x";
/// A failed lookup is tried again after this long (network down, new store page).
const RETRY_AFTER_MS: i64 = 7 * 24 * 3600 * 1000;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Cover,
    Hero,
    Logo,
}

impl Kind {
    const ALL: [Kind; 3] = [Kind::Cover, Kind::Hero, Kind::Logo];

    fn file(self) -> &'static str {
        match self {
            Kind::Cover => "cover.jpg",
            Kind::Hero => "hero.jpg",
            Kind::Logo => "logo.png",
        }
    }

    /// File names Steam uses in its cache, best first.
    fn steam_cache_names(self) -> &'static [&'static str] {
        match self {
            Kind::Cover => &["library_600x900_2x.jpg", "library_600x900.jpg", "library_capsule.jpg"],
            Kind::Hero => &["library_hero.jpg"],
            Kind::Logo => &["logo.png"],
        }
    }

    /// Keys in the store API's asset list, best first.
    fn asset_keys(self) -> &'static [&'static str] {
        match self {
            Kind::Cover => &["library_capsule_2x", "library_capsule"],
            Kind::Hero => &["library_hero"],
            Kind::Logo => &["library_logo"],
        }
    }

    /// Pre-2024 games: fixed CDN paths, best first.
    fn legacy_cdn_names(self) -> &'static [&'static str] {
        match self {
            Kind::Cover => &["library_600x900_2x.jpg", "library_600x900.jpg"],
            Kind::Hero => &["library_hero.jpg"],
            Kind::Logo => &["logo.png"],
        }
    }
}

pub struct Art {
    wake: Mutex<Sender<()>>,
}

/// Starts the art worker; it runs after every library scan and on request.
pub fn init(app: &AppHandle, db_path: PathBuf, data_dir: PathBuf, log: AppLog) {
    let (tx, rx) = channel::<()>();
    app.manage(Art { wake: Mutex::new(tx.clone()) });
    let listener = tx.clone();
    app.listen("library-changed", move |_| {
        let _ = listener.send(());
    });
    // One pass at start-up too: the first library scan may finish before this listener exists.
    let _ = tx.send(());
    let app = app.clone();
    let _ = std::thread::Builder::new().name("art".into()).spawn(move || {
        let art_dir = data_dir.join("art");
        while rx.recv().is_ok() {
            while rx.try_recv().is_ok() {}
            let conn = match db::open(&db_path) {
                Ok(c) => c,
                Err(e) => {
                    log.line(format!("Artwork: could not open the database: {e}"));
                    continue;
                }
            };
            let found = run_pass(&conn, &art_dir, &log, &app);
            if found > 0 {
                log.line(format!("Artwork: found art for {found} game(s)"));
            }
            upgrade_covers(&conn, &art_dir, &log, &app);
        }
    });
}

/// Looks again at every game (e.g. after turning downloads on).
pub fn refresh(app: &AppHandle, retry_failed: bool) {
    if retry_failed {
        if let Some(state) = app.try_state::<crate::AppState>() {
            let _ = crate::with_db(&state, |conn| {
                conn.execute("UPDATE games SET art_checked_at = NULL WHERE cover_path IS NULL", [])
                    .map_err(|e| e.to_string())
            });
        }
    }
    if let Some(art) = app.try_state::<Art>() {
        if let Ok(tx) = art.wake.lock() {
            let _ = tx.send(());
        }
    }
}

struct Pending {
    id: i64,
    name: String,
    store: String,
    store_id: Option<String>,
    steam_appid: Option<i64>,
}

fn run_pass(conn: &Connection, art_dir: &Path, log: &AppLog, app: &AppHandle) -> usize {
    let allow_network = crate::shell::load_settings(conn).fetch_art;
    let now = games::now_ms();
    let pending: Vec<Pending> = {
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, name, store, store_id, steam_appid FROM games
             WHERE ignored = 0 AND (art_checked_at IS NULL
                OR (cover_path IS NULL AND art_checked_at < ?1))
             ORDER BY installed DESC, id",
        ) else {
            return 0;
        };
        stmt.query_map([now - RETRY_AFTER_MS], |r| {
            Ok(Pending { id: r.get(0)?, name: r.get(1)?, store: r.get(2)?, store_id: r.get(3)?, steam_appid: r.get(4)? })
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    };
    if pending.is_empty() {
        return 0;
    }
    let client = Client::new();
    let steam_cache = library::steam::steam_root().map(|r| r.join("appcache").join("librarycache"));
    let mut found = 0;
    for game in pending {
        let appid = game.steam_appid.or_else(|| {
            if game.store == "steam" {
                game.store_id.as_deref().and_then(|s| s.parse().ok())
            } else if allow_network {
                client.search_appid(&game.name)
            } else {
                None
            }
        });
        let dir = art_dir.join(game.id.to_string());
        let mut paths: [Option<PathBuf>; 3] = [None, None, None];
        if let Some(appid) = appid {
            let assets = if allow_network { client.assets(appid) } else { None };
            // The 600x900 cover from the store first; the cache has 300x450.
            if allow_network {
                paths[0] = client.download(appid, Kind::Cover, assets.as_ref(), &dir, true);
            }
            for (i, kind) in Kind::ALL.into_iter().enumerate() {
                if paths[i].is_none() {
                    paths[i] = steam_cache.as_deref().and_then(|c| copy_from_cache(c, appid, kind, &dir));
                }
            }
            if allow_network {
                for (i, kind) in Kind::ALL.into_iter().enumerate() {
                    if paths[i].is_none() {
                        paths[i] = client.download(appid, kind, assets.as_ref(), &dir, false);
                    }
                }
            }
        }
        let result = conn.execute(
            "UPDATE games SET steam_appid = ?1, cover_path = ?2, hero_path = ?3, logo_path = ?4, art_checked_at = ?5
             WHERE id = ?6",
            params![
                appid,
                paths[0].as_ref().map(|p| p.display().to_string()),
                paths[1].as_ref().map(|p| p.display().to_string()),
                paths[2].as_ref().map(|p| p.display().to_string()),
                now,
                game.id
            ],
        );
        if let Err(e) = result {
            log.line(format!("Artwork: could not save for {}: {e}", game.name));
        }
        if paths[0].is_some() {
            found += 1;
            let _ = app.emit("art-changed", game.id);
        }
    }
    found
}

/// Once, when downloads are allowed: covers found before 600x900 ones were
/// preferred are replaced by the store's 600x900 cover where it has one.
fn upgrade_covers(conn: &Connection, art_dir: &Path, log: &AppLog, app: &AppHandle) {
    if !crate::shell::load_settings(conn).fetch_art || games::get_setting::<bool>(conn, COVERS_2X_DONE) == Some(true) {
        return;
    }
    let pending: Vec<(i64, i64)> = conn
        .prepare("SELECT id, steam_appid FROM games WHERE cover_path IS NOT NULL AND steam_appid IS NOT NULL")
        .and_then(|mut stmt| stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .unwrap_or_default();
    let client = Client::new();
    let mut upgraded = 0;
    for (id, appid) in pending {
        let assets = client.assets(appid);
        let Some(path) = client.download(appid, Kind::Cover, assets.as_ref(), &art_dir.join(id.to_string()), true)
        else {
            continue;
        };
        // art_checked_at is the UI's art version: a new one loads the new file.
        let saved = conn.execute(
            "UPDATE games SET cover_path = ?1, art_checked_at = ?2 WHERE id = ?3",
            params![path.display().to_string(), games::now_ms(), id],
        );
        if saved.is_ok() {
            upgraded += 1;
            let _ = app.emit("art-changed", id);
        }
    }
    log.line(format!("Artwork: {upgraded} cover(s) replaced by 600x900 ones"));
    let _ = games::set_setting(conn, COVERS_2X_DONE, &true);
}

/// Finds `kind` for `appid` in Steam's cache (flat or one hashed folder deep).
fn copy_from_cache(cache: &Path, appid: i64, kind: Kind, dest_dir: &Path) -> Option<PathBuf> {
    let app_dir = cache.join(appid.to_string());
    for name in kind.steam_cache_names() {
        let flat = app_dir.join(name);
        let found = if flat.is_file() {
            Some(flat)
        } else {
            std::fs::read_dir(&app_dir).ok()?.flatten().map(|e| e.path().join(name)).find(|p| p.is_file())
        };
        if let Some(src) = found {
            if std::fs::metadata(&src).map(|m| m.len() > 1024).unwrap_or(false) {
                std::fs::create_dir_all(dest_dir).ok()?;
                let dest = dest_dir.join(kind.file());
                std::fs::copy(&src, &dest).ok()?;
                return Some(dest);
            }
        }
    }
    None
}

/// Compares names ignoring case, symbols (™ ® ©, punctuation) and spacing.
/// JPEG, PNG or WebP by their first bytes (the only formats Steam serves).
fn is_image(b: &[u8]) -> bool {
    b.starts_with(&[0xFF, 0xD8, 0xFF])
        || b.starts_with(b"\x89PNG\r\n\x1a\n")
        || (b.len() > 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP")
}

pub fn name_key(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Words that make an edition of the same game, not a different game.
const EDITION_WORDS: [&str; 10] = [
    "edition", "remaster", "remastered", "definitive", "deluxe", "goty", "gameoftheyear", "directorscut", "redux", "enhanced",
];

/// Picks the search result whose name matches the game: exact first, then one
/// that differs only by an edition suffix ("…: The Complete Edition"), so a
/// sequel or spin-off ("Subnautica: Below Zero") is never taken.
fn pick_match(game_name: &str, results: &[(i64, String)]) -> Option<i64> {
    let key = name_key(game_name);
    if key.len() < 2 {
        return None;
    }
    let edition_of = |longer: &str, shorter: &str| {
        longer.strip_prefix(shorter).is_some_and(|rest| EDITION_WORDS.iter().any(|w| rest.contains(w)))
    };
    results.iter().find(|(_, n)| name_key(n) == key).map(|(id, _)| *id).or_else(|| {
        results
            .iter()
            .find(|(_, n)| {
                let k = name_key(n);
                k.len() >= 6 && key.len() >= 6 && (edition_of(&k, &key) || edition_of(&key, &k))
            })
            .map(|(id, _)| *id)
    })
}

struct Client {
    agent: ureq::Agent,
}

impl Client {
    fn new() -> Client {
        let config = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).build();
        Client { agent: config.into() }
    }

    fn get_text(&self, url: &str, query: &[(&str, &str)]) -> Option<String> {
        let mut request = self.agent.get(url);
        for (k, v) in query {
            request = request.query(*k, *v);
        }
        request.call().ok()?.into_body().read_to_string().ok()
    }

    fn search_appid(&self, name: &str) -> Option<i64> {
        let text = self.get_text(
            "https://store.steampowered.com/api/storesearch/",
            &[("term", name), ("l", "english"), ("cc", "US")],
        )?;
        let json: Value = serde_json::from_str(&text).ok()?;
        let results: Vec<(i64, String)> = json["items"]
            .as_array()?
            .iter()
            .filter(|i| i["type"] == "app")
            .filter_map(|i| Some((i["id"].as_i64()?, i["name"].as_str()?.to_string())))
            .collect();
        pick_match(name, &results)
    }

    /// The store's asset list: (url format, { key: file }).
    fn assets(&self, appid: i64) -> Option<Value> {
        let input = format!(
            r#"{{"ids":[{{"appid":{appid}}}],"context":{{"language":"english","country_code":"US"}},"data_request":{{"include_assets":true}}}}"#
        );
        let text = self.get_text(
            "https://api.steampowered.com/IStoreBrowseService/GetItems/v1/",
            &[("input_json", &input)],
        )?;
        let json: Value = serde_json::from_str(&text).ok()?;
        Some(json["response"]["store_items"][0]["assets"].clone()).filter(|a| a.is_object())
    }

    /// `hires_only`: only the 600x900 (`_2x`) files.
    fn download(&self, appid: i64, kind: Kind, assets: Option<&Value>, dest_dir: &Path, hires_only: bool) -> Option<PathBuf> {
        let wanted = |name: &str| !hires_only || name.contains("_2x");
        let mut urls = Vec::new();
        if let Some(assets) = assets {
            let format = assets["asset_url_format"].as_str().unwrap_or("");
            for key in kind.asset_keys().iter().filter(|k| wanted(k)) {
                if let Some(file) = assets[*key].as_str() {
                    urls.push(format!("{CDN}{}", format.replace("${FILENAME}", file)));
                }
            }
        }
        for name in kind.legacy_cdn_names().iter().filter(|n| wanted(n)) {
            urls.push(format!("{CDN}steam/apps/{appid}/{name}"));
        }
        for url in urls {
            let Ok(response) = self.agent.get(&url).call() else { continue };
            let Ok(bytes) = response.into_body().with_config().limit(8 << 20).read_to_vec() else { continue };
            if bytes.len() < 1024 || !is_image(&bytes) {
                continue;
            }
            std::fs::create_dir_all(dest_dir).ok()?;
            let dest = dest_dir.join(kind.file());
            std::fs::write(&dest, &bytes).ok()?;
            return Some(dest);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_across_symbols_and_editions() {
        assert_eq!(name_key("Until Dawn™"), name_key("Until Dawn"));
        let results = vec![
            (1238103, "Titanfall® 2: Prime Titan Bundle".to_string()),
            (1237970, "Titanfall® 2".to_string()),
        ];
        assert_eq!(pick_match("Titanfall 2", &results), Some(1237970));
        let results = vec![(1, "Assassin's Creed® Unity".to_string())];
        assert_eq!(pick_match("Assassin's Creed Unity", &results), Some(1));
        let results = vec![(7, "Grand Theft Auto IV: The Complete Edition".to_string())];
        assert_eq!(pick_match("Grand Theft Auto IV", &results), Some(7));
        assert_eq!(pick_match("Metro Exodus Enhanced Edition", &[(3, "Metro Exodus".to_string())]), Some(3));
        assert_eq!(pick_match("Doom", &[(9, "Doom Eternal".to_string())]), None);
        assert_eq!(pick_match("Subnautica", &[(5, "Subnautica: Below Zero".to_string())]), None, "a sequel is not an edition");
    }
}
