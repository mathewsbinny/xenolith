//! xenolith `port-fbrb --game bfbc2 --platform x360` as a recipe [`Porter`] (round ONS-PORT-01b): what a recipe's
//! `port` source is made with, in process, the same call the command makes (`apps/xenolith/src/cli.rs`
//! `port-fbrb`, no Havok options: the Onslaught recipes' ports are made without them).
//!
//! Its cache key holds the versions of the stages `port-fbrb` runs ([`PORT_STAGES`], from the stage table
//! `apps/xenolith/src/stages.rs`, as `xenolith contract` reports them in `stage_versions`): a stage bump re-ports,
//! an unchanged table reuses the cached output. Built only with this crate's `xma` feature, so the wave stage's output
//! is the one the `xenolith` executable writes (a build without the XMA decoder writes other bytes).

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use x360_frostbite::bundle_port::{GameProfile, PortOptions, SourcePlatform, port_fbrb_bytes};
use xenolith_recipe::xbox::Porter;

/// The porter's id (in the cache key and record).
pub const PORTER_ID: &str = "port-fbrb --game bfbc2 --platform x360";

/// The stages whose output `port-fbrb` writes (all of its kinds but the BFBC1-only DBX upgrades): their versions key
/// the port cache. `havok.550` is listed though the Onslaught ports run without Havok options: a key that is too
/// wide only costs a re-port.
pub const PORT_STAGES: &[&str] = &[
    "fbrb.container",
    "anim.tree",
    "texture.x360",
    "mesh",
    "havok.550",
    "terrain",
    "wave",
    "sound.template",
    "granny",
    "shaderdb.strip",
    "apt.bigf",
    "port.inline",
];

/// `port-fbrb` of a BFBC2 Xbox 360 bundle.
#[derive(Debug, Clone)]
pub struct FbrbPorter {
    versions: String,
}

impl FbrbPorter {
    /// A porter keyed by `stage_versions` (`xenolith contract`'s `stage_versions`).
    ///
    /// # Errors
    /// A stage of [`PORT_STAGES`] missing from `stage_versions` (a build that cannot run it).
    pub fn new(stage_versions: &BTreeMap<String, u32>) -> Result<Self, String> {
        let mut parts = Vec::with_capacity(PORT_STAGES.len());
        for id in PORT_STAGES {
            let v = stage_versions
                .get(*id)
                .ok_or_else(|| format!("stage `{id}` is not in the stage versions: this build cannot port"))?;
            parts.push(format!("{id}={v}"));
        }
        Ok(Self {
            versions: parts.join(" "),
        })
    }
}

impl Porter for FbrbPorter {
    fn id(&self) -> &str {
        PORTER_ID
    }

    fn versions(&self) -> &str {
        &self.versions
    }

    fn port(&self, input: &Path, out: &mut dyn Write) -> Result<(), String> {
        let raw = std::fs::read(input).map_err(|e| format!("{}: {e}", input.display()))?;
        let opts = PortOptions::for_game(GameProfile::Bfbc2, SourcePlatform::Xbox360);
        let (pc, _) = port_fbrb_bytes(&raw, &opts).map_err(|e| format!("{}: {e}", input.display()))?;
        drop(raw);
        out.write_all(&pc).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn versions_key_every_port_stage_in_order() {
        let mut v: BTreeMap<String, u32> = PORT_STAGES.iter().map(|s| ((*s).to_owned(), 1)).collect();
        let p = FbrbPorter::new(&v).unwrap();
        assert!(p.versions().starts_with("fbrb.container=1 anim.tree=1 "));
        assert_eq!(p.versions().split(' ').count(), PORT_STAGES.len());
        v.insert("mesh".into(), 2);
        let q = FbrbPorter::new(&v).unwrap();
        assert_ne!(p.versions(), q.versions());
        v.remove("wave");
        assert!(FbrbPorter::new(&v).unwrap_err().contains("wave"));
    }
}
