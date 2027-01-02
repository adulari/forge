//! The Forge benchmark mirror: the published, keyless copy of the Artificial Analysis indices.
//!
//! A scheduled workflow runs `forge benchmarks --export-mirror` with the maintainers' key and
//! publishes the result; clients without a key read it here. The same document shape is bundled
//! into the binary as the last-resort snapshot.

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use forge_mesh::bench::source_row_key;
use serde_json::{json, Value};

use super::carry::{self, round2, Document, PublishedRow};
use super::{now, resolve_coding, Dataset, Feed, Row};

pub(crate) const ATTRIBUTION_LINE: &str =
    "Benchmark data: Artificial Analysis (artificialanalysis.ai)";
const ATTRIBUTION_TEXT: &str = "Benchmark data: Artificial Analysis";
const ATTRIBUTION_URL: &str = "https://artificialanalysis.ai";

pub(super) const MIRROR_SCHEMA: i64 = 1;
pub(super) const SITE_URL: &str = "https://forge.adulari.dev/data/benchmarks.json";
pub(super) const RELEASE_URL: &str =
    "https://github.com/adulari/forge/releases/download/benchmarks-data/benchmarks.json";
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);

/// Refresh with `scripts/refresh-benchmarks-snapshot.sh` when preparing a release.
const SNAPSHOT: &str = include_str!("../../data/benchmarks-snapshot.json");

/// A mirror document as a client ranks on it.
pub(super) struct Mirror {
    pub source_fetched_at: i64,
    pub data: Dataset,
}

pub(super) fn snapshot() -> Option<Mirror> {
    parse_mirror(SNAPSHOT)
}

/// Estimated coding indices are read as missing and estimated again from the same rows. That keeps
/// the document's `coding_estimated` flag: taken as measured, an estimate would decide code-heavy
/// work.
pub(super) fn parse_mirror(body: &str) -> Option<Mirror> {
    let doc = parse_document(body)?;
    let rated: HashSet<String> = doc
        .rows
        .iter()
        .filter(|r| r.carried_since.is_none())
        .map(|r| source_row_key(&r.name).0)
        .collect();
    let carried = doc
        .rows
        .iter()
        .filter(|r| r.carried_since.is_some() && !rated.contains(&source_row_key(&r.name).0))
        .map(|r| r.name.clone())
        .collect();
    Some(Mirror {
        source_fetched_at: doc.source_fetched_at,
        data: Dataset {
            rows: doc
                .rows
                .into_iter()
                .map(|r| (r.name, r.intelligence, r.coding))
                .collect(),
            index_version: doc.index_version,
            carried,
        },
    })
}

pub(super) fn parse_document(body: &str) -> Option<Document> {
    let v: Value = serde_json::from_str(body).ok()?;
    if v.get("schema").and_then(Value::as_i64) != Some(MIRROR_SCHEMA) {
        return None;
    }
    let source_fetched_at = v.get("source_fetched_at").and_then(Value::as_i64)?;
    let flag = |m: &Value, key: &str| m.get(key).and_then(Value::as_bool).unwrap_or(false);
    let mut raw: Vec<Row> = Vec::new();
    let mut rows: Vec<PublishedRow> = Vec::new();
    for m in v.get("models")?.as_array()? {
        let (Some(name), Some(intelligence), Some(coding)) = (
            m.get("name").and_then(Value::as_str),
            m.get("intelligence").and_then(Value::as_f64),
            m.get("coding").and_then(Value::as_f64),
        ) else {
            continue;
        };
        raw.push((name.to_string(), intelligence, Some(coding)));
        rows.push(PublishedRow {
            name: name.to_string(),
            intelligence,
            coding: (!flag(m, "coding_estimated")).then_some(coding),
            prior: m.get("prior").and_then(Value::as_f64),
            carried_since: flag(m, "carried").then(|| {
                m.get("rated_at")
                    .and_then(Value::as_i64)
                    .unwrap_or(source_fetched_at)
            }),
        });
    }
    validate(&raw).ok()?;
    Some(Document {
        index_version: v.get("intelligence_index_version").and_then(Value::as_f64),
        source_fetched_at,
        rows,
    })
}

/// A feed that is empty, non-finite or off the 0–100 scale is a broken publish, not data to rank on.
pub(super) fn validate(rows: &[Row]) -> Result<(), String> {
    if rows.is_empty() {
        return Err("no models".into());
    }
    for (name, intel, coding) in rows {
        for x in std::iter::once(*intel).chain(*coding) {
            if !x.is_finite() || !(0.0..=100.0).contains(&x) {
                return Err(format!("{name}: index {x} outside 0-100"));
            }
        }
    }
    Ok(())
}

/// The fewest rated models a feed on a new index version may hold: half of the 112 in the smallest
/// v5.1 feed seen (2026-12).
const MIN_RATED_ON_NEW_INDEX: usize = 56;

/// A feed that rates fewer than half the models the previous publish rated is a truncated response.
/// Carried models do not count on either side. A new index version is the exception, because the
/// source starts it with current models only; it has a fixed minimum instead.
pub(super) fn check_not_shrunk(new: usize, previous: usize, new_index: bool) -> Result<(), String> {
    if new * 2 >= previous || (new_index && new >= MIN_RATED_ON_NEW_INDEX) {
        return Ok(());
    }
    Err(format!(
        "rated model count fell from {previous} to {new} (more than 50%)"
    ))
}

pub(super) fn build_mirror(doc: &Document, generated_at: i64) -> Value {
    let rows: Vec<Row> = doc
        .rows
        .iter()
        .map(|r| (r.name.clone(), r.intelligence, r.coding))
        .collect();
    let mut models: Vec<_> = doc.rows.iter().zip(resolve_coding(&rows)).collect();
    models.sort_by(|(a, _), (b, _)| {
        b.intelligence
            .total_cmp(&a.intelligence)
            .then_with(|| a.name.cmp(&b.name))
    });
    let models: Vec<Value> = models
        .into_iter()
        .map(|(row, (_, _, coding, estimated))| {
            let mut m = json!({
                "name": row.name,
                "intelligence": row.intelligence,
                "coding": round2(coding),
                "coding_estimated": estimated,
            });
            if let Some(prior) = row.prior {
                m["prior"] = json!(prior);
            }
            if let Some(since) = row.carried_since {
                m["carried"] = json!(true);
                m["rated_at"] = json!(since);
            }
            m
        })
        .collect();
    let mut out = json!({
        "schema": MIRROR_SCHEMA,
        "generated_at": generated_at,
        "source_fetched_at": doc.source_fetched_at,
        "attribution": { "text": ATTRIBUTION_TEXT, "url": ATTRIBUTION_URL },
        "models": models,
    });
    if let Some(version) = doc.index_version {
        out["intelligence_index_version"] = json!(version);
    }
    out
}

pub(super) enum Fetched {
    Fresh {
        mirror: Mirror,
        url: String,
        etag: Option<String>,
    },
    NotModified,
}

/// Try each URL in turn; the first that answers with a valid document (or 304) wins. `etag` is
/// sent only to the URL it was issued by, since the two hosts do not share validators.
pub(super) async fn fetch_mirror(
    urls: &[String],
    etag: Option<&(String, String)>,
) -> Option<Fetched> {
    let client = forge_provider::bundled_http_client();
    for url in urls {
        let mut req = client.get(url).timeout(FETCH_TIMEOUT);
        if let Some((tag_url, tag)) = etag {
            if tag_url == url {
                req = req.header(reqwest::header::IF_NONE_MATCH, tag);
            }
        }
        let Ok(resp) = req.send().await else {
            tracing::debug!("benchmark mirror unreachable");
            continue;
        };
        if resp.status() == reqwest::StatusCode::NOT_MODIFIED {
            return Some(Fetched::NotModified);
        }
        if !resp.status().is_success() {
            tracing::debug!("benchmark mirror returned {}", resp.status());
            continue;
        }
        let etag = resp
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let Ok(body) = resp.text().await else {
            continue;
        };
        if let Some(mirror) = parse_mirror(&body) {
            return Some(Fetched::Fresh {
                mirror,
                url: url.clone(),
                etag,
            });
        }
        tracing::debug!("benchmark mirror body rejected");
    }
    None
}

/// `forge benchmarks --export-mirror PATH [--previous PATH]`: fetch the feed with the key in the
/// environment, transform it to the published schema, validate it, and write it. Fails without
/// writing when the result is not safe to publish.
pub(crate) async fn export(path: &Path, previous: Option<&Path>, allow_shrink: bool) -> Result<()> {
    let Some(key) = forge_config::benchmark_api_key() else {
        bail!("ARTIFICIALANALYSIS_API_KEY is not set");
    };
    let feed = super::fetch_api(super::API_URL, &key)
        .await
        .map_err(|e| anyhow::anyhow!("the Artificial Analysis API fetch failed: {e}"))?;
    let doc = build_checked(&feed, previous, allow_shrink, now())?;
    std::fs::write(path, serde_json::to_vec_pretty(&doc)?)
        .with_context(|| format!("writing {}", path.display()))?;
    println!("exported to {}", path.display());
    Ok(())
}

/// Combine the feed with the previous publish and validate the result.
pub(super) fn build_checked(
    feed: &Feed,
    previous: Option<&Path>,
    allow_shrink: bool,
    now: i64,
) -> Result<Value> {
    let mut document = Document::rated(feed, now);
    if let Some(path) = previous.filter(|p| p.exists()) {
        let body =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        match parse_document(&body) {
            Some(old) => document = combine(&old, feed, allow_shrink, now)?,
            None if allow_shrink => {}
            // It is the only copy of the models the feed no longer rates.
            None => bail!("refusing to publish: {} is not readable", path.display()),
        }
    }
    println!(
        "{} models rated, {} carried over",
        document.rated_count(),
        document.rows.len() - document.rated_count()
    );
    let doc = build_mirror(&document, now);
    parse_document(&doc.to_string()).context("exported document failed validation")?;
    Ok(doc)
}

fn combine(old: &Document, feed: &Feed, allow_shrink: bool, now: i64) -> Result<Document> {
    let new_index = feed
        .index_version
        .is_some_and(|v| Some(v) != old.index_version);
    if !allow_shrink {
        if let Err(e) = check_not_shrunk(feed.rows.len(), old.rated_count(), new_index) {
            bail!("refusing to publish: {e}");
        }
    }
    match carry::merge(old, feed, now) {
        Ok(merged) => {
            if let Some(c) = &merged.conversion {
                // Shows whether the bars in forge-mesh's capability.rs still sit where they should.
                println!(
                    "converting from {} models rated on both index versions: 20 becomes {:.1}, 8 becomes {:.1}",
                    merged.pairs,
                    c.convert(20.0),
                    c.convert(8.0)
                );
            }
            Ok(merged.document)
        }
        Err(_) if allow_shrink => Ok(Document::rated(feed, now)),
        Err(carry::TooFewPairs(n)) => bail!(
            "refusing to publish: the index version changed and only {n} models are rated on both \
             versions (need {}), too few to convert the rest",
            carry::MIN_PAIRS
        ),
    }
}
