//! Keeping the models the source stopped rating.
//!
//! Artificial Analysis rates only current models on a new Intelligence Index version (v5 kept about
//! 120 of 704), and a new version is a new scale, not an offset. A published model the feed no
//! longer rates is carried over: its last score is converted to the current scale through the models
//! rated on both, and it is dropped [`MAX_AGE_SECS`] after the source last rated it.

use std::collections::HashMap;

use forge_mesh::bench::{source_row_key, BenchEffort};

use super::Feed;

/// How long a model outlives its last real rating. Zero publishes only what the source rates today.
pub(super) const MAX_AGE_SECS: i64 = 180 * 24 * 3600;
/// Fewer models than this rated on both scales say nothing reliable about the rest.
pub(super) const MIN_PAIRS: usize = 10;
/// Where the conversion would be flat, models still keep their old order: this many new points per
/// old point.
const MIN_SLOPE: f64 = 0.05;

/// One model of a published document.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PublishedRow {
    pub name: String,
    pub intelligence: f64,
    /// Only a coding index the source measured; an estimate is recomputed by whoever reads it.
    pub coding: Option<f64>,
    /// The model's score on the index version before the current one. Kept on rated rows too, so
    /// that every publish converts from the original scores: converting the previous result again
    /// each time would let one temporary dip lower the carried models for good.
    pub prior: Option<f64>,
    /// Set on a carried row: when the source last rated it (unix seconds).
    pub carried_since: Option<i64>,
}

pub(super) struct Document {
    pub index_version: Option<f64>,
    pub source_fetched_at: i64,
    pub rows: Vec<PublishedRow>,
}

impl Document {
    pub(super) fn rated(feed: &Feed, source_fetched_at: i64) -> Self {
        Self {
            index_version: feed.index_version,
            source_fetched_at,
            rows: feed
                .rows
                .iter()
                .map(|(name, intelligence, coding)| PublishedRow {
                    name: name.clone(),
                    intelligence: round2(*intelligence),
                    coding: *coding,
                    prior: None,
                    carried_since: None,
                })
                .collect(),
        }
    }

    pub(super) fn rated_count(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.carried_since.is_none())
            .count()
    }
}

pub(super) fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// Old scale to new scale, as a line through the models rated on both.
///
/// It is the lower envelope of those models, not a best fit, because models move by different
/// amounts (v4 to v5.1: 46.3 to 27, but 48.1 to 47). A best fit would place a carried model above a
/// rated one that used to beat it. Each point is lowered until no model with a higher old score has
/// a lower new one, so that cannot happen.
#[derive(Debug)]
pub(super) struct Conversion(Vec<(f64, f64)>);

impl Conversion {
    pub(super) fn fit(mut pairs: Vec<(f64, f64)>) -> Option<Self> {
        pairs.retain(|(old, _)| *old > 0.0);
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        pairs.dedup_by(|later, first| later.0 == first.0);
        if pairs.len() < MIN_PAIRS {
            return None;
        }
        for i in (0..pairs.len() - 1).rev() {
            let (next_old, next_new) = pairs[i + 1];
            let limit = next_new - MIN_SLOPE * (next_old - pairs[i].0);
            pairs[i].1 = pairs[i].1.min(limit).max(0.0);
        }
        Some(Self(pairs))
    }

    /// Outside the rated range the nearest model's ratio applies.
    pub(super) fn convert(&self, old: f64) -> f64 {
        let above = self.0.partition_point(|(o, _)| *o < old);
        let (lo, hi) = match above {
            0 => ((0.0, 0.0), self.0[0]),
            n if n == self.0.len() => ((0.0, 0.0), self.0[n - 1]),
            n => (self.0[n - 1], self.0[n]),
        };
        let new = lo.1 + (old - lo.0) * (hi.1 - lo.1) / (hi.0 - lo.0);
        (new * 10_000.0).round().clamp(0.0, 1_000_000.0) / 10_000.0
    }
}

/// A model's rows, best score first, as `(rung, position)`.
type Ladders = HashMap<String, Vec<(Option<BenchEffort>, usize)>>;

fn ladders(rows: &[PublishedRow]) -> Ladders {
    let mut order: Vec<usize> = (0..rows.len()).collect();
    order.sort_by(|a, b| rows[*b].intelligence.total_cmp(&rows[*a].intelligence));
    let mut out = Ladders::new();
    for i in order {
        let (model, rung) = source_row_key(&rows[i].name);
        out.entry(model).or_default().push((rung, i));
    }
    out
}

/// The row in `theirs` that measured the same thing as row `at` of `ours`. Same model and rung; or,
/// when the two sides share no rung and one of them does not name its rung, each side's best row.
fn counterpart(
    ours: &[(Option<BenchEffort>, usize)],
    theirs: &[(Option<BenchEffort>, usize)],
    at: usize,
) -> Option<usize> {
    let (rung, _) = ours.iter().find(|(_, i)| *i == at)?;
    if let Some((_, i)) = theirs.iter().find(|(r, _)| r == rung) {
        return Some(*i);
    }
    let shared = ours.iter().any(|(r, _)| theirs.iter().any(|(t, _)| t == r));
    let (our_best, their_best) = (ours[0], theirs[0]);
    let unnamed = our_best.0.is_none() || their_best.0.is_none();
    (!shared && unnamed && our_best.1 == at).then_some(their_best.1)
}

/// Whether the feed's rows for a model replace its published row for `rung`. A rung the feed skips
/// stays carried beside the rungs it rates; an unnamed rung on either side stands for the model.
fn replaced(rung: Option<BenchEffort>, feed: &[(Option<BenchEffort>, usize)]) -> bool {
    rung.is_none() || feed.iter().any(|(r, _)| *r == rung) || feed.iter().all(|(r, _)| r.is_none())
}

#[derive(Debug)]
pub(super) struct TooFewPairs(pub usize);

pub(super) struct Merged {
    pub document: Document,
    /// The conversion used, for the publish log.
    pub conversion: Option<Conversion>,
    pub pairs: usize,
}

/// The document to publish: everything `feed` rates, plus the models of `previous` it does not.
pub(super) fn merge(previous: &Document, feed: &Feed, now: i64) -> Result<Merged, TooFewPairs> {
    let mut document = Document::rated(feed, now);
    document.index_version = feed.index_version.or(previous.index_version);
    let rescaled = document.index_version != previous.index_version;

    let (old, new) = (ladders(&previous.rows), ladders(&document.rows));
    for (model, ours) in &new {
        let Some(theirs) = old.get(model) else {
            continue;
        };
        for (_, at) in ours {
            if let Some(i) = counterpart(ours, theirs, *at) {
                let before = &previous.rows[i];
                document.rows[*at].prior = if rescaled {
                    Some(before.intelligence)
                } else {
                    before.prior
                };
            }
        }
    }
    let pairs: Vec<(f64, f64)> = document
        .rows
        .iter()
        .filter_map(|r| Some((r.prior?, r.intelligence)))
        .collect();
    let pair_count = pairs.len();
    let conversion = Conversion::fit(pairs);

    let mut carried = Vec::new();
    for row in &previous.rows {
        let (model, rung) = source_row_key(&row.name);
        if new.get(&model).is_some_and(|feed| replaced(rung, feed)) {
            continue;
        }
        let since = row.carried_since.unwrap_or(previous.source_fetched_at);
        if now - since > MAX_AGE_SECS {
            continue;
        }
        let (intelligence, prior) = if rescaled {
            let Some(c) = &conversion else {
                return Err(TooFewPairs(pair_count));
            };
            (c.convert(row.intelligence), Some(row.intelligence))
        } else if row.carried_since.is_none() {
            // Rated on this very scale until now: its last score stands as it is.
            (row.intelligence, None)
        } else {
            let converted = row.prior.zip(conversion.as_ref());
            (
                converted.map_or(row.intelligence, |(prior, c)| c.convert(prior)),
                row.prior,
            )
        };
        carried.push(PublishedRow {
            name: row.name.clone(),
            intelligence,
            coding: None,
            prior,
            carried_since: Some(since),
        });
    }
    document.rows.extend(carried);
    Ok(Merged {
        document,
        conversion,
        pairs: pair_count,
    })
}
