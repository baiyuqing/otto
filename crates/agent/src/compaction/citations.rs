//! Optional local evidence annotations. Ordinary summaries remain valid.

use super::*;
use otto_core::session::recall::{CitationSources, Claim, MAX_CLAIMS, SourceRef};
use std::collections::BTreeSet;

/// A dedicated final one-line JSON trailer preserves the existing free-text
/// summary format and required headings. Drop malformed or unknown citations
/// without treating unsupported claims as verified evidence.
pub(super) fn split(summary: &str) -> (&str, Vec<Claim>) {
    let Some((prose, trailer)) = summary.rsplit_once("\nOTTO_SOURCE_CLAIMS: ") else {
        return (summary, Vec::new());
    };
    let mut claims = serde_json::from_str::<Vec<Claim>>(trailer).unwrap_or_default();
    claims.truncate(MAX_CLAIMS);
    (prose.trim_end(), claims)
}

pub(super) fn previous_claims(
    previous: &[Claim],
    sources: &CitationSources,
    redactor: &otto_redact::redactor::Redactor,
) -> Vec<Claim> {
    previous
        .iter()
        .filter_map(|claim| safe_claim(claim.clone(), redactor))
        .filter(|claim| {
            claim
                .refs
                .iter()
                .chain(&claim.supersedes)
                .all(|reference| sources.inherited.contains(reference))
        })
        .take(MAX_CLAIMS)
        .collect()
}

pub(super) fn collect(
    old: Vec<Claim>,
    candidates: impl IntoIterator<Item = (Claim, BTreeSet<SourceRef>)>,
    redactor: &otto_redact::redactor::Redactor,
) -> Vec<Claim> {
    let mut result = old.clone();
    for (claim, allowed) in candidates {
        let Some(mut claim) = safe_claim(claim, redactor) else {
            continue;
        };
        if !claim
            .refs
            .iter()
            .all(|reference| allowed.contains(reference))
        {
            continue;
        }
        claim.refs.sort();
        claim.refs.dedup();
        claim.supersedes.sort();
        claim.supersedes.dedup();
        // Supersession needs fresh evidence and an exact, unredacted scope
        // label matching an inherited claim. This is not entailment checking.
        if !claim.supersedes.is_empty() {
            let matched = |previous: &Claim, reference: &SourceRef| {
                previous.scope == claim.scope && previous.refs.contains(reference)
            };
            if !claim
                .supersedes
                .iter()
                .all(|r| old.iter().any(|p| matched(p, r)))
            {
                claim.supersedes.clear();
            } else {
                result.retain(|p| !claim.supersedes.iter().any(|r| matched(p, r)));
            }
        }
        if !result.contains(&claim) {
            result.push(claim);
        }
    }
    // Prefer newly asserted claims when the checkpoint's bounded list fills.
    let excess = result.len().saturating_sub(MAX_CLAIMS);
    result.drain(..excess);
    result
}

fn safe_claim(mut claim: Claim, redactor: &otto_redact::redactor::Redactor) -> Option<Claim> {
    if !claim.valid_shape() {
        return None;
    }
    let scope = redactor.redact_local_recall(&claim.scope)?;
    if scope != claim.scope {
        return None;
    }
    claim.text = redactor.redact_local_recall(&claim.text)?;
    claim.valid_shape().then_some(claim)
}

pub(super) fn allowed_for(messages: &[Message], sources: &CitationSources) -> BTreeSet<SourceRef> {
    messages
        .iter()
        .enumerate()
        .filter_map(|(i, _)| {
            super::super::summary::cited_source(i, messages, Some(&sources.fresh)).cloned()
        })
        .collect()
}
