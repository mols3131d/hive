//! Compare locates the oldest page after the local anchor. Read each
//! decision independently. Signing and checkpoint eligibility belong to
//! the caller, which must never treat a prefix as the current branch state.
use serde::Deserialize;

use super::{
    CONTROL, Commit, Github, MAX_CHAIN, MAX_CONTROL, Result, conflict, gh, oid, unverified,
};

// GitHub can include file patches on page one. Ignore those fields and
// bound the response separately from single-commit metadata.
const COMPARE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Deserialize)]
struct Reference {
    sha: String,
}

#[derive(Deserialize)]
struct Candidate {
    sha: String,
    parents: [Reference; 1],
}

#[derive(Deserialize)]
struct Comparison {
    status: String,
    base_commit: Reference,
    merge_base_commit: Reference,
    ahead_by: usize,
    behind_by: usize,
    total_commits: usize,
    commits: Vec<Candidate>,
}

impl Comparison {
    fn validate(&self, anchor: &str, tip: &str) -> Result<()> {
        if self.status != "ahead"
            || self.base_commit.sha != anchor
            || self.merge_base_commit.sha != anchor
            || self.behind_by != 0
            || self.ahead_by == 0
            || self.ahead_by != self.total_commits
            || self.commits.len() != self.ahead_by.min(MAX_CHAIN)
        {
            return Err(unverified());
        }
        let mut parent = anchor;
        for (index, candidate) in self.commits.iter().enumerate() {
            let id = oid(&candidate.sha)?;
            if candidate.parents[0].sha != parent
                || id == anchor
                || (id == tip) != (index + 1 == self.ahead_by)
                || self.commits[..index].iter().any(|commit| commit.sha == id)
            {
                return Err(unverified());
            }
            parent = id;
        }
        Ok(())
    }
}

impl Github {
    /// Up to 64 contiguous decisions after the anchor, oldest first.
    pub(crate) fn checkpoint_prefix(&self, anchor: &str) -> Result<Vec<Commit>> {
        oid(anchor)?;
        self.verify()?;
        let tip = self.tip(&self.control_branch)?;
        let mut prefix = Vec::new();
        if tip != anchor {
            let endpoint = format!(
                "repos/{}/compare/{anchor}...{tip}?per_page={MAX_CHAIN}&page=1",
                self.repo
            );
            let page: Comparison = gh::json(&endpoint, COMPARE_BYTES)?;
            page.validate(anchor, &tip)?;
            for candidate in page.commits {
                let decision = self.decision(candidate.sha, CONTROL, MAX_CONTROL)?;
                if decision.parent != candidate.parents[0].sha {
                    return Err(unverified());
                }
                prefix.push(decision);
            }
        }
        if self.tip(&self.control_branch)? != tip {
            return Err(conflict());
        }
        Ok(prefix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_page_reaches_the_pinned_tip_exactly_when_complete() {
        let anchor = "a".repeat(40);
        let id = |i: usize| format!("{i:040x}");
        let base = || Reference {
            sha: anchor.clone(),
        };
        let mut page = Comparison {
            status: "ahead".into(),
            base_commit: base(),
            merge_base_commit: base(),
            ahead_by: MAX_CHAIN,
            behind_by: 0,
            total_commits: MAX_CHAIN,
            commits: (1..=MAX_CHAIN)
                .map(|i| Candidate {
                    sha: id(i),
                    parents: [if i == 1 {
                        base()
                    } else {
                        Reference { sha: id(i - 1) }
                    }],
                })
                .collect(),
        };
        let last = id(MAX_CHAIN);
        let later = id(MAX_CHAIN + 1);
        page.validate(&anchor, &last).unwrap();
        assert!(page.validate(&anchor, &later).is_err());
        page.ahead_by += 1;
        assert!(page.validate(&anchor, &later).is_err());
        page.total_commits += 1;
        assert!(page.validate(&anchor, &last).is_err());
        assert!(page.validate(&anchor, &id(2)).is_err());
        page.validate(&anchor, &later).unwrap();
        page.behind_by = 1;
        assert!(page.validate(&anchor, &later).is_err());
    }
}
