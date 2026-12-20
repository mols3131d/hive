use crate::dolt::is_uuid;
use crate::error::{ErrorCode, HiveError};
use crate::sync::package::MAX_CIPHERTEXT_BYTES;

use super::{Github, Result, gh, uncertain, unverified};

const ASSET_LIMIT: usize = 1000;
// Release responses can embed all 1,000 assets. Skip their fields during
// deserialization and enumerate independently in bounded pages below.
const RELEASE_BYTES: usize = 16 * 1024 * 1024;
const PAGE_BYTES: usize = 2 * 1024 * 1024;

#[derive(serde::Deserialize)]
struct Release {
    id: u64,
    immutable: bool,
    draft: bool,
}

#[derive(serde::Deserialize)]
struct Asset {
    id: u64,
    name: String,
    size: usize,
    state: String,
}

impl Github {
    fn release(&self) -> String {
        format!("repos/{}/releases/{}", self.repo, self.release_id)
    }

    // Bound pagination explicitly. Do not trust embedded or partial lists.
    fn assets(&self) -> Result<Vec<Asset>> {
        self.verify()?;
        let release = self.release();
        let metadata: Release = gh::json(&release, RELEASE_BYTES)?;
        if metadata.id != self.release_id || metadata.immutable || metadata.draft {
            return Err(unverified());
        }
        let mut assets = Vec::new();
        for page in 1..=ASSET_LIMIT / 100 {
            let batch: Vec<Asset> = gh::json(
                &format!("{release}/assets?per_page=100&page={page}"),
                PAGE_BYTES,
            )?;
            let count = batch.len();
            if count > 100 {
                return Err(unverified());
            }
            assets.extend(batch);
            if count < 100 {
                break;
            }
        }
        Ok(assets)
    }

    fn check_capacity(&self, name: Option<&str>) -> Result<()> {
        let assets = self.assets()?;
        if assets.len() >= ASSET_LIMIT {
            return Err(HiveError::new(
                ErrorCode::ContextLimit,
                "The approved release is full.",
            ));
        }
        if assets.iter().any(|asset| Some(asset.name.as_str()) == name) {
            return Err(HiveError::new(
                ErrorCode::AlreadyExists,
                "This attachment name is already in use.",
            ));
        }
        Ok(())
    }

    pub(crate) fn preflight(&self) -> Result<String> {
        self.check_capacity(None)?;
        self.tip(&self.control_branch)
    }

    pub(crate) fn upload(&self, id: &str, bytes: &[u8]) -> Result<u64> {
        if !is_uuid(id) || bytes.is_empty() || bytes.len() > MAX_CIPHERTEXT_BYTES {
            return Err(unverified());
        }
        let name = format!("hive-{id}.gpg");
        self.check_capacity(Some(&name))?;
        let endpoint = format!(
            "https://uploads.github.com/{}/assets?name={name}",
            self.release()
        );
        // A lost acknowledgement is possible. Never replay an upload.
        let _ = gh::post(&endpoint, "Content-Type: application/octet-stream", bytes);
        let assets = self.assets().map_err(|_| uncertain())?;
        let mut matching = assets.iter().filter(|asset| asset.name == name);
        let asset = matching.next().ok_or_else(uncertain)?;
        if matching.next().is_some()
            || asset.size != bytes.len()
            || self.read_asset(asset).map_err(|_| uncertain())? != bytes
        {
            return Err(uncertain());
        }
        Ok(asset.id)
    }

    pub(crate) fn download(&self, asset_id: u64) -> Result<Vec<u8>> {
        let assets = self.assets()?;
        let asset = assets
            .iter()
            .find(|asset| asset.id == asset_id)
            .ok_or_else(unverified)?;
        self.read_asset(asset)
    }

    fn read_asset(&self, asset: &Asset) -> Result<Vec<u8>> {
        if asset.id == 0
            || asset.state != "uploaded"
            || asset.size == 0
            || asset.size > MAX_CIPHERTEXT_BYTES
            || !asset
                .name
                .strip_prefix("hive-")
                .and_then(|s| s.strip_suffix(".gpg"))
                .is_some_and(is_uuid)
        {
            return Err(unverified());
        }
        let body = gh::raw(
            &format!("repos/{}/releases/assets/{}", self.repo, asset.id),
            "Accept: application/octet-stream",
            asset.size,
        )?;
        if body.len() != asset.size {
            return Err(unverified());
        }
        Ok(body)
    }
}
