//! Resolve just one entry at a pinned commit. A null entry alone cannot
//! establish absence before enrollment or before replacing a README.
use serde_json::{Value, json};

use super::{Commit, Github, MAX_CONTROL, MAX_README, Result, gh, oid, sha, unverified};

#[derive(Clone, Copy)]
pub(super) enum File {
    Control,
    Readme,
}

impl File {
    pub(super) fn path(self) -> &'static str {
        match self {
            Self::Control => "hive-control.json",
            Self::Readme => "README.md",
        }
    }

    fn limit(self) -> usize {
        match self {
            Self::Control => MAX_CONTROL,
            Self::Readme => MAX_README,
        }
    }

    fn blob_info(self, entry: &Value) -> Result<(&str, usize)> {
        let size = entry["size"].as_u64().ok_or_else(unverified)?;
        let id = object_id(entry)?;
        let blob = &entry["object"];
        if entry["name"] != self.path()
            || entry["path"] != self.path()
            || entry["type"] != "blob"
            || entry["mode"] != 0o100644
            || size > self.limit() as u64
            || blob["__typename"] != "Blob"
            || object_id(blob)? != id
            || blob["byteSize"] != size
        {
            return Err(unverified());
        }
        Ok((id, size as usize))
    }
}

const QUERY: &str = r#"
query($owner: String!, $name: String!, $oid: GitObjectID!, $path: String!) {
  repository(owner: $owner, name: $name, followRenames: false) {
    id
    object(oid: $oid) {
      __typename
      oid
      ... on Commit {
        tree { oid }
        parents(first: 2) { totalCount nodes { oid } pageInfo { hasNextPage } }
        file(path: $path) {
          name path type mode oid size
          object { __typename oid ... on Blob { byteSize } }
        }
      }
    }
  }
}"#;

fn object_id(value: &Value) -> Result<&str> {
    oid(value["oid"].as_str().ok_or_else(unverified)?)
}

struct Metadata {
    tree: String,
    single_parent: Option<String>,
    entry: Value,
}

impl Metadata {
    fn parse(mut response: Value, repository: &str, id: &str) -> Result<Self> {
        if response.get("errors").is_some() {
            return Err(unverified());
        }
        let repo = &response["data"]["repository"];
        let commit = &repo["object"];
        if repo["id"] != repository || commit["__typename"] != "Commit" || object_id(commit)? != id
        {
            return Err(unverified());
        }
        let tree = object_id(&commit["tree"])?.to_owned();
        let parents = &commit["parents"];
        let count = parents["totalCount"].as_u64().ok_or_else(unverified)?;
        let nodes = parents["nodes"].as_array().ok_or_else(unverified)?;
        if nodes.len() as u64 != count.min(2) || parents["pageInfo"]["hasNextPage"] != (count > 2) {
            return Err(unverified());
        }
        let single_parent = match nodes.as_slice() {
            [parent] => Some(object_id(parent)?.to_owned()),
            [first, second] => {
                object_id(first)?;
                object_id(second)?;
                None
            }
            _ => None,
        };
        let entry = response["data"]["repository"]["object"]
            .get_mut("file")
            .ok_or_else(unverified)?
            .take();
        Ok(Self {
            tree,
            single_parent,
            entry,
        })
    }
}

impl Github {
    fn metadata(&self, id: &str, file: File) -> Result<Metadata> {
        let (owner, name) = self.repo.split_once('/').ok_or_else(unverified)?;
        let response = gh::query(&json!({
            "query": QUERY,
            "variables": {"owner": owner, "name": name, "oid": oid(id)?, "path": file.path()},
        }))?;
        Metadata::parse(response, &self.node_id, id)
    }

    fn blob(&self, entry: &Value, file: File) -> Result<Vec<u8>> {
        let (id, size) = file.blob_info(entry)?;
        let endpoint = format!("repos/{}/git/blobs/{id}", self.repo);
        let body = gh::raw(&endpoint, "Accept: application/vnd.github.raw+json", size)?;
        if body.len() != size {
            return Err(unverified());
        }
        Ok(body)
    }

    // Only the trusted seed and the previous README may lack this file.
    pub(super) fn initial_file(&self, id: &str, file: File) -> Result<Option<Vec<u8>>> {
        let meta = self.metadata(id, file)?;
        if !meta.entry.is_null() {
            return self.blob(&meta.entry, file).map(Some);
        }
        let tree = self.git(&format!("trees/{}", meta.tree))?;
        if sha(&tree)? != meta.tree || tree["truncated"] != false {
            return Err(unverified());
        }
        for entry in tree["tree"].as_array().ok_or_else(unverified)? {
            let path = entry["path"].as_str().ok_or_else(unverified)?;
            if path.is_empty() || path.contains('/') || path == file.path() {
                return Err(unverified());
            }
        }
        Ok(None)
    }

    pub(super) fn decision(&self, id: String, file: File) -> Result<Commit> {
        let meta = self.metadata(&id, file)?;
        Ok(Commit {
            oid: id,
            parent: meta.single_parent.ok_or_else(unverified)?,
            body: self.blob(&meta.entry, file)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_binds_the_destination_object_and_complete_parent_page() {
        let id = "a".repeat(40);
        let response = json!({"data": {"repository": {"id": "repo", "object": {
            "__typename": "Commit", "oid": id, "tree": {"oid": "b".repeat(40)},
            "parents": {"totalCount": 1, "nodes": [{"oid": "c".repeat(40)}],
                        "pageInfo": {"hasNextPage": false}},
            "file": null
        }}}});
        let meta = Metadata::parse(response.clone(), "repo", &id).unwrap();
        assert_eq!(meta.single_parent, Some("c".repeat(40)));
        assert!(Metadata::parse(response.clone(), "other", &id).is_err());
        for (field, value) in [
            ("/__typename", json!("Tree")),
            ("/oid", json!("d".repeat(40))),
            ("/tree/oid", json!("B".repeat(40))),
            ("/parents/totalCount", json!(2)),
            ("/parents/nodes", json!([])),
            ("/parents/nodes/0", Value::Null),
            ("/parents/nodes/0/oid", json!("invalid")),
            ("/parents/pageInfo/hasNextPage", json!(true)),
            ("", Value::Null),
        ] {
            let mut bad = response.clone();
            *bad["data"]["repository"]["object"]
                .pointer_mut(field)
                .unwrap() = value;
            assert!(Metadata::parse(bad, "repo", &id).is_err(), "{field}");
        }
    }

    #[test]
    fn only_exact_regular_blob_metadata_within_each_limit_is_eligible() {
        for file in [File::Control, File::Readme] {
            let id = "f".repeat(40);
            let entry = json!({
                "name": file.path(), "path": file.path(), "type": "blob",
                "mode": 33188, "oid": id, "size": file.limit(),
                "object": {"__typename": "Blob", "oid": id, "byteSize": file.limit()}
            });
            assert_eq!(file.blob_info(&entry).unwrap(), (id.as_str(), file.limit()));
            for (field, value) in [
                ("/name", json!("other")),
                ("/path", json!("subdir/README.md")),
                ("/type", json!("tree")),
                ("/mode", json!(0o100755)),
                ("/mode", json!(0o120000)),
                ("/mode", json!(0o160000)),
                ("/mode", json!("100644")),
                ("/size", json!(-1)),
                ("/oid", json!("short")),
                ("/object/__typename", json!("Commit")),
                ("/object/oid", json!("b".repeat(40))),
                ("/object/byteSize", json!(0)),
                ("/object", Value::Null),
            ] {
                let mut bad = entry.clone();
                *bad.pointer_mut(field).unwrap() = value;
                assert!(file.blob_info(&bad).is_err(), "{field}");
            }
            let mut large = entry;
            large["size"] = json!(file.limit() + 1);
            large["object"]["byteSize"] = large["size"].clone();
            assert!(file.blob_info(&large).is_err());
        }
    }
}
