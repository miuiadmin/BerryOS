//! Seeded host data, never a guest receipt or an installation permission.

use crate::semantic_fixture;
use berry::error::{BerryError, Result};
use clap::{Subcommand, ValueEnum};
use mkapp::{cpio::sha256_hex, gate::check_manifest_text};
use serde::Serialize;
use serde_json::json;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Write a berry.fixture.v1 host bundle without installing it.
    Gen {
        #[arg(long)]
        seed: u64,
        /// Comma-separated kinds, each at most once.
        #[arg(long, required = true, value_delimiter = ',')]
        kind: Vec<Kind>,
        /// Override the seeded 1..3 records per kind (subject to each cap).
        #[arg(long)]
        count: Option<usize>,
        /// New output directory; neither merge nor replace an existing path.
        #[arg(long)]
        out: PathBuf,
    },
}

// Explicit stream IDs: adding or reordering an unrelated kind cannot change a file.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Contacts = 1,
    Sms = 2,
    Photos = 3,
    Notes = 4,
    Tree = 5,
}

#[derive(Serialize)]
struct File {
    kind: Kind,
    app_id: &'static str,
    path: String,
    count: usize,
    sha256: String,
    fs: Option<&'static str>,
    admission: &'static str,
    #[serde(skip)]
    bytes: Vec<u8>,
}

#[derive(Serialize)]
struct Manifest {
    schema: &'static str,
    seed: u64,
    files: Vec<File>,
}

struct Stream(u64);

impl Stream {
    // SplitMix64; wrapping and sampling before conversion keep 32/64-bit hosts identical.
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }
}

// All destinations are single uppercase 8.3 leaves in DATA/<id>. fsmgr maps
// these to SBX/<id> only for an actual $appdata endpoint, never for rootfs.
fn private_scope(id: &str, stem: &str, source: Option<&str>) -> Result<Option<&'static str>> {
    for part in [id, stem] {
        if !(1..=8).contains(&part.len()) || !part.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(BerryError::protocol("invalid fixture DATA component"));
        }
    }
    let Some(text) = source else { return Ok(None) };
    let app = check_manifest_text(text).map_err(|e| BerryError::protocol(e.to_string()))?;
    if app.id != id {
        return Err(BerryError::protocol("fixture owner mismatch"));
    }
    Ok(app.fs)
}

impl Kind {
    fn spec(self) -> (&'static str, &'static str, usize, Option<&'static str>) {
        match self {
            Self::Contacts => (
                "CONTACTS",
                "CONTACTS",
                10,
                Some(include_str!("../../../user/bins/contacts/manifest.toml")),
            ),
            Self::Sms => (
                "MMS",
                "MMS",
                3,
                Some(include_str!("../../../user/bins/messages/manifest.toml")),
            ),
            Self::Photos => (
                "PHOTOS",
                "PHOTOS",
                12,
                Some(include_str!("../../../user/bins/photos/manifest.toml")),
            ),
            Self::Notes => ("NOTES", "NOTES", 16, None), // No installed NOTES application.
            Self::Tree => (
                "APPDEMO",
                "TREE",
                berry_ui::A11Y_MAX,
                Some(include_str!("../../../user/bins/appdemo/manifest.toml")),
            ),
        }
    }

    fn generate(self, seed: u64, count: Option<usize>) -> Result<File> {
        let (app_id, stem, cap, source) = self.spec();
        let fs = private_scope(app_id, stem, source)?;
        let mut rng = Stream(seed ^ self as u64);
        // Always reserve the first draw, including for an explicit --count.
        let default_count = 1 + (rng.next() % 3) as usize;
        let n = count.unwrap_or(default_count);
        if !(1..=cap).contains(&n) {
            return Err(BerryError::protocol(format!(
                "{app_id} count must be 1..={cap}"
            )));
        }
        let bytes = match self {
            Self::Photos => {
                // Exact grammar of photos::jsn_parse, including key order and no final LF.
                let mut slots = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
                let mut del = ['1'; 12];
                let mut fav = ['0'; 12];
                for i in 0..n {
                    slots.swap(i, i + (rng.next() % (12 - i) as u64) as usize);
                    del[slots[i]] = '0';
                    if rng.next() & 1 != 0 {
                        fav[slots[i]] = '1';
                    }
                }
                let del: String = del.into_iter().collect();
                let fav: String = fav.into_iter().collect();
                format!(r#"{{"schema":1,"del":"{del}","fav":"{fav}"}}"#).into_bytes()
            }
            Self::Tree => {
                let regions: Vec<_> = (0..n)
                    .map(|i| {
                        json!({
                            "node_id": i + 1, "parent_id": usize::from(i != 0),
                            "x": 0, "y": i * 12, "w": 192, "h": 12,
                            "role": berry_ui::ROLE_TEXT, "state": berry_ui::sem::A11Y_STATE_VISIBLE,
                            "actions": 0, "label": format!("Node-{:016x}", rng.next()),
                        })
                    })
                    .collect();
                let src = serde_json::to_vec(
                    &json!({"schema": semantic_fixture::SCHEMA, "regions": regions}),
                )?;
                semantic_fixture::encode(&src)?; // Same bounded P0 vocabulary as semantic-fixture.
                src
            }
            _ => {
                let records: Vec<_> = (1..=n).map(|i| {
                    let token = rng.next();
                    match self {
                        Self::Contacts => json!({"name": format!("Test{:04X}", token as u16),
                            "phone": format!("555-01{i:02}"), "star": token & 1 != 0}),
                        Self::Sms => json!({"thread": i, "peer": format!("555-01{i:02}"),
                            "text": format!("Test SMS {token:016x}")}),
                        Self::Notes => json!({"title": format!("Note {i}"), "text": format!("Test note {token:016x}")}),
                        _ => unreachable!(),
                    }
                }).collect();
                serde_json::to_vec(&json!({"schema": 1, "records": records}))?
            }
        };
        Ok(File {
            kind: self,
            app_id,
            path: format!("DATA/{app_id}/{stem}.JSN"),
            count: n,
            sha256: sha256_hex(&bytes),
            fs,
            admission: if fs == Some("$appdata") {
                "allowed"
            } else {
                "refused"
            },
            bytes,
        })
    }
}

fn generate(seed: u64, mut kinds: Vec<Kind>, count: Option<usize>) -> Result<Manifest> {
    kinds.sort_unstable();
    if kinds.is_empty() || kinds.windows(2).any(|w| w[0] == w[1]) {
        return Err(BerryError::protocol(
            "expected a nonempty set of unique fixture kinds",
        ));
    }
    let files = kinds
        .into_iter()
        .map(|kind| kind.generate(seed, count))
        .collect::<Result<_>>()?;
    Ok(Manifest {
        schema: "berry.fixture.v1",
        seed,
        files,
    })
}

fn write_new(path: &Path, data: &[u8]) -> Result<()> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?
        .write_all(data)?;
    Ok(())
}

impl Command {
    pub fn run(self, json: bool) -> Result<()> {
        let Self::Gen {
            seed,
            kind,
            count,
            out,
        } = self;
        let manifest = generate(seed, kind, count)?;
        let summary = serde_json::to_string(&manifest)?;
        // Validate everything first. Reserve a fresh root, never descend into a
        // preexisting DATA symlink, and publish the manifest last.
        fs::create_dir(&out)?;
        let publish = || -> Result<()> {
            fs::create_dir(out.join("DATA"))?;
            for file in &manifest.files {
                fs::create_dir(out.join("DATA").join(file.app_id))?;
                write_new(&out.join(&file.path), &file.bytes)?;
            }
            write_new(&out.join("manifest.json"), summary.as_bytes())
        };
        if let Err(e) = publish() {
            let _ = fs::remove_dir_all(&out);
            return Err(e);
        }
        if json {
            println!("{summary}");
        } else {
            println!(
                "wrote {} offline fixtures: {}",
                manifest.files.len(),
                out.join("manifest.json").display()
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_and_schema_are_stable_across_subsets_and_order() {
        let kinds = Kind::value_variants().to_vec();
        let manifest = generate(7, kinds.clone(), None).unwrap();
        let other = generate(7, kinds.iter().rev().copied().collect(), None).unwrap();
        assert_eq!(
            serde_json::to_vec(&manifest).unwrap(),
            serde_json::to_vec(&other).unwrap()
        );
        let doc = serde_json::to_value(&manifest).unwrap();
        assert_eq!(doc["schema"], "berry.fixture.v1");
        assert_eq!(doc["seed"], 7);
        let names: Vec<_> = doc["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["kind"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["contacts", "sms", "photos", "notes", "tree"]);
        for (file, again) in manifest.files.iter().zip(other.files) {
            assert_eq!(file.bytes, again.bytes);
            assert_eq!(file.sha256, sha256_hex(&file.bytes));
            let expected = if matches!(file.kind, Kind::Contacts | Kind::Sms) { "allowed" } else { "refused" };
            assert_eq!(file.admission, expected);
            assert_eq!(
                file.kind.generate(7, Some(file.count)).unwrap().bytes,
                file.bytes
            );
            assert_ne!(file.kind.generate(8, None).unwrap().bytes, file.bytes);
        }
        assert_eq!(
            doc["files"][2],
            json!({
                "kind": "photos", "app_id": "PHOTOS", "path": "DATA/PHOTOS/PHOTOS.JSN", "count": 2,
                "fs": "rootfs", "admission": "refused",
                "sha256": "74aa9590027602264d97a87c2f3376cf4425e6f827d7c94b2db9a4098374b00e"
            })
        );
    }

    #[test]
    fn bounded_unique_kinds() {
        assert!(generate(0, vec![], None).is_err());
        assert!(generate(0, vec![Kind::Sms; 2], None).is_err());
        for &kind in Kind::value_variants() {
            let cap = kind.spec().2;
            assert!(kind.generate(0, Some(0)).is_err());
            assert!(kind.generate(0, Some(cap + 1)).is_err());
            assert_eq!(kind.generate(u64::MAX, Some(cap)).unwrap().count, cap);
        }
    }

    #[test]
    fn private_scope_requires_matching_owner_and_fat_leaf() {
        let photos = Kind::Photos.spec().3.unwrap();
        assert_eq!(
            private_scope("PHOTOS", "PHOTOS", Some(photos)).unwrap(),
            Some("rootfs")
        );
        let sandbox = photos.replace("rootfs", "$appdata");
        assert_eq!(
            private_scope("PHOTOS", "PHOTOS", Some(&sandbox)).unwrap(),
            Some("$appdata")
        );
        assert!(private_scope("MMS", "PHOTOS", Some(photos)).is_err());
        for bad in ["", "..", "../MMS", "A/B", "A.", "photos", "ABCDEFGHI"] {
            assert!(private_scope("PHOTOS", bad, Some(photos)).is_err());
        }
    }
}
