//! Resumable, verified download of an update package.

use crate::check::Offer;
use crate::http::Http;
use crate::{Result, UpdateError, hex};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Downloads `offer`'s package into `dir` and returns the verified file.
///
/// An interrupted download leaves `<name>.part` behind and the next call
/// resumes it with an HTTP range request. The file is only renamed to its
/// final name after its size and SHA-256 match the signed manifest; on a
/// mismatch it is deleted.
pub fn download(
    http: &dyn Http,
    offer: &Offer,
    dir: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<PathBuf> {
    let asset = &offer.asset;
    fs::create_dir_all(dir).map_err(UpdateError::io("create", dir))?;
    let final_path = dir.join(&asset.name);
    if final_path.exists() {
        if verify_file(&final_path, &asset.sha256, asset.size)? {
            progress(asset.size, asset.size);
            return Ok(final_path);
        }
        fs::remove_file(&final_path).map_err(UpdateError::io("remove", &final_path))?;
    }

    let part = dir.join(format!("{}.part", asset.name));
    let mut have = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if have >= asset.size {
        let _ = fs::remove_file(&part);
        have = 0;
    }
    let range = format!("bytes={have}-");
    let headers: Vec<(&str, &str)> = if have > 0 { vec![("Range", range.as_str())] } else { vec![] };
    let resp = http.get(&offer.download_url, &headers)?;
    let mut file = match resp.status {
        206 if have > 0 => OpenOptions::new().append(true).open(&part).map_err(UpdateError::io("open", &part))?,
        200 => {
            have = 0;
            File::create(&part).map_err(UpdateError::io("create", &part))?
        }
        status => return Err(UpdateError::Status { status, url: offer.download_url.clone() }),
    };

    let mut body = resp.body;
    let mut buf = vec![0u8; 64 * 1024];
    let mut received = have;
    progress(received, asset.size);
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(UpdateError::Cancelled);
        }
        let n = body.read(&mut buf).map_err(|e| UpdateError::Network(e.to_string()))?;
        if n == 0 {
            break;
        }
        received += n as u64;
        if received > asset.size {
            drop(file);
            let _ = fs::remove_file(&part);
            return Err(UpdateError::Invalid("download is larger than the signed size".into()));
        }
        file.write_all(&buf[..n]).map_err(UpdateError::io("write", &part))?;
        progress(received, asset.size);
    }
    file.sync_all().map_err(UpdateError::io("flush", &part))?;
    drop(file);

    if received < asset.size {
        // Connection closed early; keep the part file so the next attempt resumes.
        return Err(UpdateError::Network(format!("download ended early ({received} of {} bytes)", asset.size)));
    }
    if !verify_file(&part, &asset.sha256, asset.size)? {
        let _ = fs::remove_file(&part);
        return Err(UpdateError::ChecksumMismatch);
    }
    fs::rename(&part, &final_path).map_err(UpdateError::io("rename", &part))?;
    Ok(final_path)
}

/// True if `path` has exactly `size` bytes and the given SHA-256.
pub fn verify_file(path: &Path, sha256: &str, size: u64) -> Result<bool> {
    let mut f = File::open(path).map_err(UpdateError::io("open", path))?;
    if f.metadata().map_err(UpdateError::io("stat", path))?.len() != size {
        return Ok(false);
    }
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(UpdateError::io("read", path))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(&hasher.finalize()) == sha256)
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut f, &mut hasher)?;
    Ok(hex::encode(&hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Response;
    use crate::manifest::Asset;
    use std::sync::Mutex;

    /// Serves `data`; honours `Range`; optionally cuts the first response short.
    struct RangeServer {
        data: Vec<u8>,
        cut_first_at: Mutex<Option<usize>>,
        ranges: Mutex<Vec<Option<String>>>,
    }

    impl Http for RangeServer {
        fn get(&self, _url: &str, headers: &[(&str, &str)]) -> Result<Response> {
            let range = headers.iter().find(|(k, _)| *k == "Range").map(|(_, v)| v.to_string());
            self.ranges.lock().unwrap().push(range.clone());
            let (status, mut body) = match range {
                Some(r) => {
                    let start: usize = r.trim_start_matches("bytes=").trim_end_matches('-').parse().unwrap();
                    (206, self.data[start..].to_vec())
                }
                None => (200, self.data.clone()),
            };
            if let Some(cut) = self.cut_first_at.lock().unwrap().take() {
                body.truncate(cut);
            }
            Ok(Response { status, etag: None, body: Box::new(std::io::Cursor::new(body)) })
        }
    }

    fn offer_for(data: &[u8]) -> Offer {
        Offer {
            version: "0.2.0".parse().unwrap(),
            tag: "v0.2.0".into(),
            release_url: String::new(),
            notes: String::new(),
            asset: Asset {
                name: "ember.exe".into(),
                sha256: hex::encode(&Sha256::digest(data)),
                size: data.len() as u64,
            },
            download_url: "https://dl/ember.exe".into(),
        }
    }

    #[test]
    fn interrupted_download_resumes_with_range_and_verifies() {
        let dir = tempfile::tempdir().unwrap();
        let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let server =
            RangeServer { data: data.clone(), cut_first_at: Mutex::new(Some(70_000)), ranges: Mutex::default() };
        let offer = offer_for(&data);
        let cancel = AtomicBool::new(false);

        let err = download(&server, &offer, dir.path(), &cancel, &mut |_, _| {}).unwrap_err();
        assert!(matches!(err, UpdateError::Network(_)), "{err}");
        assert_eq!(fs::metadata(dir.path().join("ember.exe.part")).unwrap().len(), 70_000);

        let mut last = (0, 0);
        let path = download(&server, &offer, dir.path(), &cancel, &mut |a, b| last = (a, b)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), data);
        assert_eq!(last, (200_000, 200_000));
        assert_eq!(*server.ranges.lock().unwrap(), [None, Some("bytes=70000-".to_string())]);
        assert!(!dir.path().join("ember.exe.part").exists());

        // Already staged and valid: no new request.
        download(&server, &offer, dir.path(), &cancel, &mut |_, _| {}).unwrap();
        assert_eq!(server.ranges.lock().unwrap().len(), 2);
    }

    #[test]
    fn checksum_mismatch_deletes_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let data = b"genuine package".to_vec();
        let mut offer = offer_for(&data);
        offer.asset.sha256 = hex::encode(&Sha256::digest(b"something else!"));
        let server = RangeServer { data, cut_first_at: Mutex::default(), ranges: Mutex::default() };
        let err = download(&server, &offer, dir.path(), &AtomicBool::new(false), &mut |_, _| {}).unwrap_err();
        assert!(matches!(err, UpdateError::ChecksumMismatch));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn oversized_download_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut offer = offer_for(b"small");
        offer.asset.size = 3;
        let server = RangeServer {
            data: b"much larger than signed".to_vec(),
            cut_first_at: Mutex::default(),
            ranges: Mutex::default(),
        };
        let err = download(&server, &offer, dir.path(), &AtomicBool::new(false), &mut |_, _| {}).unwrap_err();
        assert!(matches!(err, UpdateError::Invalid(_)), "{err}");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn cancel_stops_and_keeps_partial_file() {
        let dir = tempfile::tempdir().unwrap();
        let data = vec![1u8; 10];
        let server = RangeServer { data: data.clone(), cut_first_at: Mutex::default(), ranges: Mutex::default() };
        let err = download(&server, &offer_for(&data), dir.path(), &AtomicBool::new(true), &mut |_, _| {}).unwrap_err();
        assert!(matches!(err, UpdateError::Cancelled));
    }
}
