//! Optional transport. Callers authenticate each decision and own every
//! local transition. No workspace or lifecycle lock across these requests.
mod checkpoint;
mod file;
mod gh;
mod release;
#[cfg(test)]
mod tests;

use file::File;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::error::{ErrorCode, HiveError};

type Result<T> = std::result::Result<T, HiveError>;

const MAIN: &str = "main";
const MAX_CONTROL: usize = 64 * 1024;
const MAX_README: usize = 128 * 1024;
const MAX_CHAIN: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Github {
    pub(crate) repo: String,
    pub(crate) repo_id: u64,
    pub(crate) node_id: String,
    pub(crate) account: String,
    pub(crate) release_id: u64,
    pub(crate) control_branch: String,
}

#[derive(Debug)]
pub(crate) struct Commit {
    pub(crate) oid: String,
    pub(crate) parent: String,
    pub(crate) body: Vec<u8>,
}

fn unverified() -> HiveError {
    HiveError::new(
        ErrorCode::AuthorityUnverified,
        "Could not verify the approved private GitHub destination or its contents.",
    )
}

fn uncertain() -> HiveError {
    HiveError::new(
        ErrorCode::UnknownWriteOutcome,
        "GitHub publication is unconfirmed. Inspect the destination before continuing.",
    )
}

fn conflict() -> HiveError {
    HiveError::new(
        ErrorCode::ConcurrentChange,
        "The GitHub branch no longer matches the reviewed parent.",
    )
}

fn oid(value: &str) -> Result<&str> {
    if value.len() == 40
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        Ok(value)
    } else {
        Err(unverified())
    }
}

fn sha(value: &Value) -> Result<&str> {
    oid(value["sha"].as_str().ok_or_else(unverified)?)
}

impl Github {
    fn verify(&self) -> Result<()> {
        let (owner, name) = self.repo.split_once('/').ok_or_else(unverified)?;
        let valid = |s: &str| {
            !s.is_empty()
                && !matches!(s, "." | "..")
                && s.len() <= 100
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        };
        let branch = &self.control_branch;
        if !valid(owner)
            || !valid(name)
            || !valid(&self.account)
            || self.node_id.is_empty()
            || self.repo_id == 0
            || self.release_id == 0
            || branch.len() > 100
            || !(branch == "hive-control"
                || branch.strip_prefix("hive-control-").is_some_and(|suffix| {
                    !suffix.is_empty()
                        && suffix
                            .bytes()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                }))
        {
            return Err(unverified());
        }
        if gh::get("user")?["login"] != self.account {
            return Err(unverified());
        }
        let repo = gh::get(&format!("repos/{}", self.repo))?;
        if repo["id"] != self.repo_id
            || repo["node_id"] != self.node_id
            || repo["full_name"] != self.repo
            || repo["private"] != true
            || repo["visibility"] != "private"
            || repo["default_branch"] != MAIN
            || repo["archived"] != false
            || repo["disabled"] != false
            || repo["permissions"]["push"] != true
            || repo["permissions"]["pull"] != true
        {
            return Err(unverified());
        }
        Ok(())
    }

    fn git(&self, path: &str) -> Result<Value> {
        gh::get(&format!("repos/{}/git/{path}", self.repo))
    }

    fn tip(&self, branch: &str) -> Result<String> {
        let value = self.git(&format!("ref/heads/{branch}"))?;
        if value["ref"] != format!("refs/heads/{branch}") || value["object"]["type"] != "commit" {
            return Err(unverified());
        }
        Ok(sha(&value["object"])?.to_owned())
    }

    // Enrollment and new offers only. Never gate recovery on spare release
    // slots or on proving the absence of a file at an old seed.
    pub(crate) fn preflight(&self, expected: &str, seed: &str) -> Result<()> {
        self.check_capacity(None)?;
        let tip = self.tip(&self.control_branch)?;
        if tip != expected {
            return Err(unverified());
        }
        if tip == seed {
            self.initial_file(&tip, File::Control)?;
        } else {
            self.decision(tip, File::Control)?;
        }
        if self.tip(&self.control_branch)? != expected {
            return Err(conflict());
        }
        Ok(())
    }

    /// Return a contiguous oldest-first suffix, excluding the trusted anchor.
    pub(crate) fn chain(&self, anchor: &str) -> Result<Vec<Commit>> {
        oid(anchor)?;
        self.verify()?;
        let tip = self.tip(&self.control_branch)?;
        let mut next = tip.clone();
        let mut chain = Vec::new();
        while next != anchor {
            if chain.len() == MAX_CHAIN {
                return Err(unverified());
            }
            let decision = self.decision(next, File::Control)?;
            next = decision.parent.clone();
            chain.push(decision);
        }
        if self.tip(&self.control_branch)? != tip {
            return Err(conflict());
        }
        chain.reverse();
        Ok(chain)
    }

    pub(crate) fn publish(&self, parent: &str, body: &[u8]) -> Result<String> {
        if body.is_empty() || body.len() > MAX_CONTROL {
            return Err(unverified());
        }
        self.cas(&self.control_branch, parent, File::Control, body)
    }

    pub(crate) fn preview_readme(&self, markdown: &str) -> Result<(String, String)> {
        self.verify()?;
        let parent = self.tip(MAIN)?;
        let previous = self
            .initial_file(&parent, File::Readme)?
            .unwrap_or_default();
        let old = std::str::from_utf8(&previous).map_err(|_| unverified())?;
        if old.contains('\0') || markdown.is_empty() || markdown.len() + old.len() + 2 > MAX_README
        {
            return Err(unverified());
        }
        if self.tip(MAIN)? != parent {
            return Err(conflict());
        }
        Ok((parent, format!("{markdown}\n\n{old}")))
    }

    pub(crate) fn publish_readme(&self, parent: &str, readme: &str) -> Result<String> {
        if readme.is_empty() || readme.contains('\0') || readme.len() > MAX_README {
            return Err(unverified());
        }
        self.cas(MAIN, parent, File::Readme, readme.as_bytes())
    }

    fn cas(&self, branch: &str, parent: &str, file: File, body: &[u8]) -> Result<String> {
        oid(parent)?;
        self.verify()?;
        if self.tip(branch)? != parent {
            return Err(conflict());
        }
        let path = file.path();
        let request = json!({
            "query": "mutation($input:CreateCommitOnBranchInput!){createCommitOnBranch(input:$input){commit{oid}}}",
            "variables":{"input":{
                "branch":{"repositoryNameWithOwner":self.repo,"branchName":branch},
                "expectedHeadOid":parent,
                "message":{"headline":format!("Update {path}")},
                "fileChanges":{"additions":[{"path":path,"contents":base64(body)}]}
            }}
        });
        // A timeout, FORBIDDEN or even an apparent success proves nothing.
        // Read back the exact one-parent commit and bytes at the current tip.
        let _ = gh::post(
            "graphql",
            "Content-Type: application/json",
            request.to_string().as_bytes(),
        );
        let observed = self.published_child(branch, parent, file).map_err(|_| {
            let mut error = uncertain();
            error.add_hint(match file {
                File::Control => "Check sync status --remote and the control history.",
                File::Readme => {
                    "Check the README and its history before reviewing a fresh preview."
                }
            });
            error
        })?;
        if observed.body != body {
            return Err(conflict());
        }
        Ok(observed.oid)
    }

    // A later descendant may already contain our write. Only a stable
    // direct child can prove either success or a competing publication.
    fn published_child(&self, branch: &str, parent: &str, file: File) -> Result<Commit> {
        self.verify()?;
        let tip = self.tip(branch)?;
        if tip == parent {
            return Err(unverified());
        }
        let observed = self.decision(tip, file)?;
        if observed.parent != parent || self.tip(branch)? != observed.oid {
            return Err(unverified());
        }
        Ok(observed)
    }
}

// GraphQL FileAddition.contents uses padded standard base64.
fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut word = [0u8; 4];
        word[1..=chunk.len()].copy_from_slice(chunk);
        let value = u32::from_be_bytes(word);
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            encoded.push(if i > chunk.len() {
                '='
            } else {
                TABLE[((value >> shift) & 63) as usize] as char
            });
        }
    }
    encoded
}
