//! Finding an update: GitHub Releases → candidate selection → signed manifest.

use crate::http::{Http, read_limited};
use crate::manifest::{self, Asset, MANIFEST_NAME, SIGNATURE_NAME};
use crate::{Channel, Result, UpdateError};
use ed25519_dalek::VerifyingKey;
use semver::Version;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct GhRelease {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    pub html_url: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub assets: Vec<GhAsset>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct GhAsset {
    pub name: String,
    pub browser_download_url: String,
    pub size: u64,
}

/// An update that passed every check and can be downloaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub version: Version,
    pub tag: String,
    pub release_url: String,
    /// Release notes as written on GitHub (Markdown, shown as plain text).
    pub notes: String,
    pub asset: Asset,
    pub download_url: String,
}

#[derive(Debug, Default)]
pub struct CheckResult {
    pub offer: Option<Offer>,
    /// Newer releases that were skipped, and why (bad signature, no build for
    /// this platform…). Shown to the user rather than silently ignored.
    pub skipped: Vec<String>,
}

/// Parses a tag such as `v0.2.0` or `0.2.0-beta.1`.
pub fn tag_version(tag: &str) -> Option<Version> {
    Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()
}

/// Releases newer than `current` that the channel allows, newest first.
pub fn candidates<'a>(releases: &'a [GhRelease], channel: Channel, current: &Version) -> Vec<(&'a GhRelease, Version)> {
    let mut out: Vec<_> = releases
        .iter()
        .filter(|r| !r.draft)
        .filter_map(|r| tag_version(&r.tag_name).map(|v| (r, v)))
        .filter(|(r, v)| v > current && (channel == Channel::Preview || (!r.prerelease && v.pre.is_empty())))
        .collect();
    out.sort_by(|a, b| b.1.cmp(&a.1));
    out
}

pub struct Checker<'a> {
    pub http: &'a dyn Http,
    pub api_url: String,
    pub keys: &'a [VerifyingKey],
    pub platform: &'a str,
    pub current: Version,
    /// Where the release list and its ETag are cached between checks.
    pub cache: Option<PathBuf>,
}

#[derive(Serialize, Deserialize)]
struct Cache {
    etag: String,
    releases: Vec<GhRelease>,
}

const API_HEADERS: [(&str, &str); 2] =
    [("Accept", "application/vnd.github+json"), ("X-GitHub-Api-Version", "2022-11-28")];

impl Checker<'_> {
    pub fn check(&self, channel: Channel) -> Result<CheckResult> {
        if self.keys.is_empty() {
            return Err(UpdateError::Disabled("no update signing key is embedded"));
        }
        let releases = self.fetch_releases()?;
        let mut result = CheckResult::default();
        for (release, version) in candidates(&releases, channel, &self.current) {
            match self.evaluate(release, &version) {
                Ok(offer) => {
                    result.offer = Some(offer);
                    break;
                }
                Err(reason) => result.skipped.push(format!("{}: {reason}", release.tag_name)),
            }
        }
        Ok(result)
    }

    fn fetch_releases(&self) -> Result<Vec<GhRelease>> {
        let cached: Option<Cache> =
            self.cache.as_ref().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok());
        let mut headers = API_HEADERS.to_vec();
        if let Some(c) = &cached {
            headers.push(("If-None-Match", &c.etag));
        }
        let resp = self.http.get(&self.api_url, &headers)?;
        match resp.status {
            304 if cached.is_some() => Ok(cached.expect("checked").releases),
            200 => {
                let body = read_limited(resp.body, 8 << 20)?;
                let releases: Vec<GhRelease> = serde_json::from_slice(&body)
                    .map_err(|e| UpdateError::Invalid(format!("GitHub release list: {e}")))?;
                if let (Some(path), Some(etag)) = (&self.cache, resp.etag) {
                    let cache = Cache { etag, releases: releases.clone() };
                    if let Some(dir) = path.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    // A failed cache write only costs a full request next time.
                    let _ = std::fs::write(path, serde_json::to_vec(&cache).unwrap_or_default());
                }
                Ok(releases)
            }
            403 | 429 => Err(UpdateError::RateLimited),
            status => Err(UpdateError::Status { status, url: self.api_url.clone() }),
        }
    }

    fn evaluate(&self, release: &GhRelease, tag_version: &Version) -> Result<Offer, String> {
        let find = |name: &str| release.assets.iter().find(|a| a.name == name);
        let (Some(m), Some(s)) = (find(MANIFEST_NAME), find(SIGNATURE_NAME)) else {
            return Err("no signed update manifest attached".into());
        };
        let fetch = |url: &str| -> Result<Vec<u8>, String> {
            let resp = self.http.get(url, &[]).map_err(|e| e.to_string())?;
            if resp.status != 200 {
                return Err(format!("HTTP {} downloading {url}", resp.status));
            }
            read_limited(resp.body, 256 << 10).map_err(|e| e.to_string())
        };
        let manifest_bytes = fetch(&m.browser_download_url)?;
        let signature = String::from_utf8(fetch(&s.browser_download_url)?).map_err(|_| "signature is not text")?;
        let manifest =
            manifest::verify(&manifest_bytes, &signature, self.keys, &release.tag_name).map_err(|e| e.to_string())?;

        if &manifest.version != tag_version {
            return Err(format!("signed version {} does not match the tag", manifest.version));
        }
        if let Some(min) = &manifest.min_from_version
            && &self.current < min
        {
            return Err(format!("requires {min} or newer to update in-app; download it from the release page"));
        }
        let Some(asset) = manifest.assets.get(self.platform) else {
            return Err(format!("no build for {}", self.platform));
        };
        let Some(gh_asset) = find(&asset.name) else {
            return Err(format!("{} is listed in the manifest but not attached", asset.name));
        };
        if gh_asset.size != asset.size {
            return Err(format!("{} size differs from the signed manifest", asset.name));
        }
        Ok(Offer {
            version: manifest.version,
            tag: release.tag_name.clone(),
            release_url: release.html_url.clone(),
            notes: release.body.clone().unwrap_or_default(),
            asset: asset.clone(),
            download_url: gh_asset.browser_download_url.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Response;
    use crate::manifest::tests::{key, sample};
    use std::collections::HashMap;
    use std::sync::Mutex;

    type Headers = Vec<(String, String)>;

    /// In-memory "internet": URL → (status, body, etag). Records requests.
    #[derive(Default)]
    pub(crate) struct FakeHttp {
        pub routes: HashMap<String, (u16, Vec<u8>, Option<String>)>,
        pub seen: Mutex<Vec<(String, Headers)>>,
    }

    impl Http for FakeHttp {
        fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<Response> {
            self.seen
                .lock()
                .unwrap()
                .push((url.into(), headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()));
            let (status, body, etag) = self.routes.get(url).cloned().unwrap_or((404, Vec::new(), None));
            Ok(Response { status, etag, body: Box::new(std::io::Cursor::new(body)) })
        }
    }

    const API: &str = "https://api.example/releases";

    fn release(tag: &str, prerelease: bool, with_manifest: bool) -> GhRelease {
        let mut assets = vec![GhAsset {
            name: "ember-windows-x86_64.exe".into(),
            browser_download_url: format!("https://dl/{tag}/ember.exe"),
            size: 10,
        }];
        if with_manifest {
            for n in [MANIFEST_NAME, SIGNATURE_NAME] {
                assets.push(GhAsset { name: n.into(), browser_download_url: format!("https://dl/{tag}/{n}"), size: 1 });
            }
        }
        GhRelease {
            tag_name: tag.into(),
            name: None,
            draft: false,
            prerelease,
            html_url: format!("https://gh/{tag}"),
            body: Some(format!("notes for {tag}")),
            assets,
        }
    }

    fn publish(http: &mut FakeHttp, tag: &str, manifest_version: &str, signer: u8) {
        let bytes = serde_json::to_vec(&sample(manifest_version)).unwrap();
        let sig = manifest::sign(&bytes, &key(signer));
        http.routes.insert(format!("https://dl/{tag}/{MANIFEST_NAME}"), (200, bytes, None));
        http.routes.insert(format!("https://dl/{tag}/{SIGNATURE_NAME}"), (200, sig.into_bytes(), None));
    }

    fn checker<'a>(http: &'a FakeHttp, keys: &'a [VerifyingKey], current: &str) -> Checker<'a> {
        Checker {
            http,
            api_url: API.into(),
            keys,
            platform: "windows-x86_64",
            current: current.parse().unwrap(),
            cache: None,
        }
    }

    #[test]
    fn candidate_selection_respects_channel_and_drafts() {
        let mut draft = release("v0.9.0", false, true);
        draft.draft = true;
        let rels = vec![
            release("v0.1.0", false, true),
            release("v0.3.0-beta.1", true, true),
            release("v0.2.0", false, true),
            draft,
            release("not-a-version", false, true),
        ];
        let cur: Version = "0.1.0".parse().unwrap();
        let stable: Vec<_> = candidates(&rels, Channel::Stable, &cur).into_iter().map(|(_, v)| v.to_string()).collect();
        assert_eq!(stable, ["0.2.0"]);
        let preview: Vec<_> =
            candidates(&rels, Channel::Preview, &cur).into_iter().map(|(_, v)| v.to_string()).collect();
        assert_eq!(preview, ["0.3.0-beta.1", "0.2.0"]);
    }

    #[test]
    fn offers_newest_valid_release_and_reports_skipped_ones() {
        let k = key(1);
        let keys = [k.verifying_key()];
        let mut http = FakeHttp::default();
        let rels =
            vec![release("v0.3.0", false, true), release("v0.2.0", false, true), release("v0.4.0", false, false)];
        http.routes.insert(API.into(), (200, serde_json::to_vec(&rels).unwrap(), None));
        publish(&mut http, "v0.3.0", "0.3.0", 99); // signed by an unknown key
        publish(&mut http, "v0.2.0", "0.2.0", 1);

        let result = checker(&http, &keys, "0.1.0").check(Channel::Stable).unwrap();
        let offer = result.offer.unwrap();
        assert_eq!(offer.version.to_string(), "0.2.0");
        assert_eq!(offer.download_url, "https://dl/v0.2.0/ember.exe");
        assert_eq!(offer.notes, "notes for v0.2.0");
        assert_eq!(result.skipped.len(), 2, "{:?}", result.skipped);
        assert!(result.skipped[0].starts_with("v0.4.0: no signed update manifest"));
        assert!(result.skipped[1].contains("not signed by the Ember Code release key"));
    }

    #[test]
    fn rejects_manifest_whose_version_differs_from_tag() {
        // A validly signed *old* manifest re-attached to a new tag must not pass.
        let k = key(1);
        let keys = [k.verifying_key()];
        let mut http = FakeHttp::default();
        http.routes.insert(API.into(), (200, serde_json::to_vec(&vec![release("v0.5.0", false, true)]).unwrap(), None));
        publish(&mut http, "v0.5.0", "0.2.0", 1);
        let result = checker(&http, &keys, "0.1.0").check(Channel::Stable).unwrap();
        assert!(result.offer.is_none());
        assert!(result.skipped[0].contains("does not match the tag"));
    }

    #[test]
    fn up_to_date_and_disabled_and_rate_limited() {
        let k = key(1);
        let keys = [k.verifying_key()];
        let mut http = FakeHttp::default();
        http.routes.insert(API.into(), (200, serde_json::to_vec(&vec![release("v0.2.0", false, true)]).unwrap(), None));
        let r = checker(&http, &keys, "0.2.0").check(Channel::Stable).unwrap();
        assert!(r.offer.is_none() && r.skipped.is_empty());

        assert!(matches!(checker(&http, &[], "0.1.0").check(Channel::Stable), Err(UpdateError::Disabled(_))));

        http.routes.insert(API.into(), (403, b"rate limited".to_vec(), None));
        assert!(matches!(checker(&http, &keys, "0.1.0").check(Channel::Stable), Err(UpdateError::RateLimited)));
    }

    #[test]
    fn etag_cache_is_sent_and_304_reuses_cached_list() {
        let dir = tempfile::tempdir().unwrap();
        let k = key(1);
        let keys = [k.verifying_key()];
        let mut http = FakeHttp::default();
        let rels = vec![release("v0.2.0", false, true)];
        http.routes.insert(API.into(), (200, serde_json::to_vec(&rels).unwrap(), Some("\"abc\"".into())));
        publish(&mut http, "v0.2.0", "0.2.0", 1);
        let mut c = checker(&http, &keys, "0.1.0");
        c.cache = Some(dir.path().join("releases.json"));
        assert!(c.check(Channel::Stable).unwrap().offer.is_some());

        let mut http2 = FakeHttp::default();
        http2.routes.insert(API.into(), (304, Vec::new(), None));
        publish(&mut http2, "v0.2.0", "0.2.0", 1);
        let mut c2 = checker(&http2, &keys, "0.1.0");
        c2.cache = c.cache.clone();
        assert!(c2.check(Channel::Stable).unwrap().offer.is_some(), "304 must reuse the cached release list");
        let seen = http2.seen.lock().unwrap();
        assert!(seen[0].1.iter().any(|(k, v)| k == "If-None-Match" && v == "\"abc\""));
    }
}
