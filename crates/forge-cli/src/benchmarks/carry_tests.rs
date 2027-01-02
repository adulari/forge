//! Publishing across an Intelligence Index version change: what the feed stopped rating is kept on
//! the new scale, never above a rated model it used to trail, and a truncated feed is still refused.

use std::path::PathBuf;

use super::carry::{merge, Conversion, Document, Merged, PublishedRow, MAX_AGE_SECS};
use super::mirror::{build_checked, build_mirror, parse_document, parse_mirror};
use super::*;

const PUBLISHED_AT: i64 = 1_793_139_369;
const DAY: i64 = 24 * 3600;

/// The models public on both scales: the mirror document of 2026-10-27 (v4) and Artificial
/// Analysis's v5.1 leaderboard, read 2027-01-02. They do not move together, which is the point.
const BOTH: [(&str, f64, f64); 13] = [
    ("Claude Opus 5.5 (Max, Default Fallback)", 57.6, 55.0),
    ("Muse Wonder Full (Max)", 55.8, 46.0),
    ("Kimi K3.1 Pro", 55.1, 43.0),
    ("Muse Wonder (Max)", 52.4, 40.0),
    ("GPT-6.1 Terra (Max)", 48.1, 47.0),
    ("MiMo-V2.6-Pro", 46.3, 27.0),
    ("Claude Haiku 5.5 (Max)", 43.4, 34.0),
    ("GLM-5.3-Flash", 41.8, 26.0),
    ("GPT-6 Luna (Max)", 38.1, 24.0),
    ("Beam 1.0", 30.3, 15.0),
    ("Nemotron 3.5 Super VL", 26.5, 13.0),
    ("Command A+", 13.1, 6.0),
    ("North Mini Code", 9.9, 3.0),
];

fn published(name: &str, intelligence: f64) -> PublishedRow {
    PublishedRow {
        name: name.into(),
        intelligence,
        coding: None,
        prior: None,
        carried_since: None,
    }
}

/// The last v4 publish: the models above, and `others`.
fn v4(others: &[(&str, f64)]) -> Document {
    Document {
        index_version: None,
        source_fetched_at: PUBLISHED_AT,
        rows: BOTH
            .iter()
            .map(|(n, old, _)| published(n, *old))
            .chain(others.iter().map(|(n, i)| published(n, *i)))
            .collect(),
    }
}

/// A v5.1 feed: the models above, models v4 never rated up to a real feed's size, and `others`.
fn v5(others: &[(&str, f64)]) -> Feed {
    Feed {
        index_version: Some(5.1),
        rows: BOTH
            .iter()
            .map(|(n, _, new)| (n.to_string(), *new, None))
            .chain((0..100).map(|i| (format!("Newcomer {i}"), 65.0 - i as f64 / 2.0, None)))
            .chain(others.iter().map(|(n, i)| (n.to_string(), *i, None)))
            .collect(),
    }
}

fn row<'a>(doc: &'a Document, name: &str) -> &'a PublishedRow {
    let mut found = doc.rows.iter().filter(|r| r.name == name);
    let row = found.next().unwrap_or_else(|| panic!("{name} is missing"));
    assert!(found.next().is_none(), "{name} is listed twice");
    row
}

fn has(doc: &Document, name: &str) -> bool {
    doc.rows.iter().any(|r| r.name == name)
}

fn merged(old: &Document, feed: &Feed, now: i64) -> Merged {
    merge(old, feed, now).expect("enough models are rated on both")
}

#[test]
fn a_carried_model_never_passes_a_rated_one_it_trailed() {
    let names: Vec<(String, f64)> = (1..=600)
        .map(|i| (format!("Retired {i}"), i as f64 / 10.0))
        .collect();
    let others: Vec<(&str, f64)> = names.iter().map(|(n, i)| (n.as_str(), *i)).collect();
    let doc = merged(&v4(&others), &v5(&[]), PUBLISHED_AT + DAY).document;

    for (rated, old, new) in BOTH {
        assert_eq!(
            row(&doc, rated).intelligence,
            new,
            "{rated} keeps its rating"
        );
        for (carried, before) in others.iter().filter(|(_, i)| *i < old) {
            let now = row(&doc, carried).intelligence;
            assert!(
                now < new,
                "{carried} ({before} -> {now}) passed {rated} ({old} -> {new})"
            );
        }
    }
    for pair in others.windows(2) {
        let (a, b) = (row(&doc, pair[0].0), row(&doc, pair[1].0));
        assert!(
            a.intelligence < b.intelligence,
            "carried models keep their order: {a:?} {b:?}"
        );
    }
}

#[test]
fn clients_rank_a_mixed_document_the_same_way_for_code_heavy_work() {
    let mut old = v4(&[("GPT-5.6 Sol (Max)", 47.0), ("Grok 4.6 (High)", 44.3)]);
    for r in &mut old.rows {
        r.coding = Some(77.0);
    }
    let doc = merged(&old, &v5(&[]), PUBLISHED_AT + DAY).document;
    let scores = parse_mirror(&build_mirror(&doc, 0).to_string())
        .unwrap()
        .data
        .scores();
    let quality = |id: &str, heavy| scores.score_for(id).unwrap().quality(heavy);
    for heavy in [false, true] {
        // 47.0 trailed Terra's 48.1, 44.3 trailed MiMo's 46.3.
        assert!(quality("x::gpt-5.6-sol", heavy) < quality("x::gpt-6.1-terra", heavy));
        assert!(quality("x::grok-4.6", heavy) < quality("x::mimo-v2.6-pro", heavy));
    }
    assert!(scores.is_carried("x::gpt-5.6-sol"));
    assert!(!scores.is_carried("x::gpt-6.1-terra"));
}

/// The bars in forge-mesh's capability.rs are these values.
#[test]
fn the_old_routing_bars_land_where_the_new_ones_are() {
    let c = Conversion::fit(BOTH.iter().map(|(_, o, n)| (*o, *n)).collect()).unwrap();
    assert!((c.convert(20.0) - 9.6).abs() < 0.05, "{}", c.convert(20.0));
    assert!((c.convert(8.0) - 2.4).abs() < 0.05, "{}", c.convert(8.0));
}

#[test]
fn an_unchanged_scale_converts_to_itself() {
    let c = Conversion::fit(BOTH.iter().map(|(_, o, _)| (*o, *o)).collect()).unwrap();
    for x in [0.0, 3.0, 20.0, 47.0, 57.6, 60.0] {
        assert!((c.convert(x) - x).abs() < 1e-3, "{x} -> {}", c.convert(x));
    }
}

#[test]
fn carried_rows_say_so_and_remember_where_they_came_from() {
    let doc = merged(
        &v4(&[("GPT-5.6 Sol (Max)", 47.0)]),
        &v5(&[]),
        PUBLISHED_AT + DAY,
    )
    .document;
    let json = build_mirror(&doc, 7);
    assert_eq!(json["schema"], 1, "installed clients keep reading it");
    assert_eq!(json["intelligence_index_version"], 5.1);
    let find = |name: &str| {
        json["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == name)
            .unwrap()
            .clone()
    };
    let sol = find("GPT-5.6 Sol (Max)");
    assert_eq!(sol["carried"], true);
    assert_eq!(sol["rated_at"], PUBLISHED_AT);
    assert_eq!(sol["prior"], 47.0);
    assert!(sol["coding"].as_f64().is_some(), "older clients require it");
    assert_eq!(sol["coding_estimated"], true);
    let terra = find("GPT-6.1 Terra (Max)");
    assert!(terra.get("carried").is_none());
    assert_eq!(terra["prior"], 48.1);
    assert_eq!(
        parse_document(&json.to_string()).unwrap().rows.len(),
        doc.rows.len()
    );
}

#[test]
fn a_dip_in_one_rating_does_not_lower_carried_models_for_good() {
    let first = merged(
        &v4(&[("GPT-5.6 Sol (Max)", 47.0)]),
        &v5(&[]),
        PUBLISHED_AT + DAY,
    )
    .document;
    let sol = |d: &Document| row(d, "GPT-5.6 Sol (Max)").intelligence;

    let mut dipped = v5(&[]);
    for r in &mut dipped.rows {
        if r.0 == "GPT-6.1 Terra (Max)" {
            r.1 = 20.0;
        }
    }
    let second = merged(&first, &dipped, PUBLISHED_AT + 2 * DAY).document;
    assert!(sol(&second) < 20.0, "still behind Terra: {}", sol(&second));
    let third = merged(&second, &v5(&[]), PUBLISHED_AT + 3 * DAY).document;
    assert_eq!(sol(&third), sol(&first));
}

#[test]
fn a_carried_model_expires_and_a_rated_one_replaces_it() {
    let old = v4(&[("GPT-5.6 Sol (Max)", 47.0)]);
    let first = merged(&old, &v5(&[]), PUBLISHED_AT + DAY).document;

    let last_day = merged(&first, &v5(&[]), PUBLISHED_AT + MAX_AGE_SECS).document;
    assert!(has(&last_day, "GPT-5.6 Sol (Max)"));
    let after = merged(&last_day, &v5(&[]), PUBLISHED_AT + MAX_AGE_SECS + 1).document;
    assert!(
        !has(&after, "GPT-5.6 Sol (Max)"),
        "the age counts from the last rating, not from the last publish"
    );

    let feed = v5(&[("GPT-5.6 Sol (Adaptive Reasoning, Max Effort)", 31.0)]);
    let again = merged(&first, &feed, PUBLISHED_AT + 2 * DAY).document;
    assert!(
        !has(&again, "GPT-5.6 Sol (Max)"),
        "same model, new spelling"
    );
}

#[test]
fn a_model_that_leaves_the_feed_keeps_its_score_on_the_same_index() {
    let first = merged(
        &v4(&[]),
        &v5(&[("Solar Mini 4.5", 23.0)]),
        PUBLISHED_AT + DAY,
    )
    .document;
    let mut doc = first;
    for day in 2..4 {
        doc = merged(&doc, &v5(&[]), PUBLISHED_AT + day * DAY).document;
        let solar = row(&doc, "Solar Mini 4.5");
        assert_eq!(solar.intelligence, 23.0);
        assert_eq!(solar.carried_since, Some(PUBLISHED_AT + DAY));
    }
}

#[test]
fn rungs_the_feed_skips_stay_on_the_ladder_but_an_unnamed_row_replaces_it() {
    let old = v4(&[
        ("Claude Haiku 5.5 (High)", 37.8),
        ("Kimi K3.1 Pro (Low)", 40.0),
        ("Qwen3.8 Plus (Max)", 36.0),
        ("Qwen3.8 Plus (Low)", 30.0),
    ]);
    // The feed names Kimi's rung now, and no longer names Qwen's.
    let mut feed = v5(&[("Qwen3.8 Plus", 21.0)]);
    for r in &mut feed.rows {
        if r.0 == "Kimi K3.1 Pro" {
            r.0 = "Kimi K3.1 Pro (Max)".into();
        }
    }
    let doc = merged(&old, &feed, PUBLISHED_AT + DAY).document;
    let haiku = row(&doc, "Claude Haiku 5.5 (High)");
    assert!(haiku.carried_since.is_some() && haiku.intelligence < 34.0);

    assert!(!has(&doc, "Kimi K3.1 Pro"));
    assert_eq!(row(&doc, "Kimi K3.1 Pro (Max)").prior, Some(55.1));
    assert!(row(&doc, "Kimi K3.1 Pro (Low)").carried_since.is_some());

    assert_eq!(row(&doc, "Qwen3.8 Plus").prior, Some(36.0), "its best rung");
    assert!(!has(&doc, "Qwen3.8 Plus (Max)") && !has(&doc, "Qwen3.8 Plus (Low)"));
}

fn write(dir: &tempfile::TempDir, doc: &Document) -> PathBuf {
    let path = dir.path().join("previous.json");
    std::fs::write(&path, build_mirror(doc, 0).to_string()).unwrap();
    path
}

fn refusal(feed: &Feed, previous: &std::path::Path) -> String {
    build_checked(feed, Some(previous), false, PUBLISHED_AT + 2 * DAY)
        .unwrap_err()
        .to_string()
}

#[test]
fn a_new_index_publishes_while_a_truncated_response_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let names: Vec<String> = (0..691).map(|i| format!("Retired {i}")).collect();
    let others: Vec<(&str, f64)> = names.iter().map(|n| (n.as_str(), 12.0)).collect();
    let old = write(&dir, &v4(&others));

    let doc = build_checked(&v5(&[]), Some(&old), false, PUBLISHED_AT + DAY).unwrap();
    assert_eq!(doc["models"].as_array().unwrap().len(), 804);

    let mut cut = v5(&[]);
    cut.rows.truncate(40);
    assert!(refusal(&cut, &old).contains("fell from 704 to 40"));

    // From then on the baseline is what was rated, so 691 carried rows cannot hide a cut.
    std::fs::write(&old, doc.to_string()).unwrap();
    assert!(refusal(&cut, &old).contains("fell from 113 to 40"));
    cut = v5(&[]);
    cut.rows.truncate(56);
    assert!(refusal(&cut, &old).contains("fell from 113 to 56"));
    assert!(build_checked(&v5(&[]), Some(&old), false, PUBLISHED_AT + 2 * DAY).is_ok());
}

#[test]
fn too_little_overlap_is_refused_unless_shrinking_is_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let old = write(&dir, &v4(&[("GPT-5.6 Sol (Max)", 47.0)]));
    let mut feed = v5(&[]);
    feed.rows.drain(..4);
    let err = refusal(&feed, &old);
    assert!(err.contains("only 9 models"), "{err}");
    let doc = build_checked(&feed, Some(&old), true, PUBLISHED_AT + DAY).unwrap();
    assert_eq!(doc["models"].as_array().unwrap().len(), feed.rows.len());
}

#[test]
fn an_unreadable_previous_publish_is_refused_because_it_holds_the_carried_models() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("previous.json");
    std::fs::write(&path, "garbage").unwrap();
    assert!(refusal(&v5(&[]), &path).contains("not readable"));
    assert!(build_checked(&v5(&[]), Some(&path), true, 1).is_ok());
    assert!(build_checked(&v5(&[]), Some(&dir.path().join("none")), false, 1).is_ok());
}
