//! Immutable export source fingerprints and lazy structural document reads.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use anyhow::{bail, Context, Result};

pub(crate) const MAX_CONTROL_DOCUMENT_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub(crate) struct ArchiveFileSnapshot {
    pub byte_count: u64,
    pub content_sha256: String,
}

impl ArchiveFileSnapshot {
    pub fn from_bytes(data: &[u8]) -> Self {
        Self {
            byte_count: data.len() as u64,
            content_sha256: crate::cas::hex_sha256(data),
        }
    }

    pub fn capture(path: &Path) -> Result<Self> {
        let (content_sha256, byte_count) = crate::cas::file_content_identity(path)?;
        Ok(Self {
            byte_count,
            content_sha256,
        })
    }

    pub fn read_control(&self, root: &Path, relative: &str) -> Result<Vec<u8>> {
        if self.byte_count > MAX_CONTROL_DOCUMENT_BYTES {
            bail!("structural export document `{relative}` exceeds metadata budget");
        }
        self.read_bounded(root, relative, MAX_CONTROL_DOCUMENT_BYTES)
    }

    fn read_bounded(&self, root: &Path, relative: &str, max_bytes: u64) -> Result<Vec<u8>> {
        if self.byte_count > max_bytes {
            bail!("archive document `{relative}` exceeds its {max_bytes}-byte limit");
        }
        let path = crate::repository_path::checked_path(root, relative)?;
        let mut data = Vec::new();
        File::open(&path)?
            .take(max_bytes + 1)
            .read_to_end(&mut data)?;
        if data.len() as u64 != self.byte_count
            || crate::cas::hex_sha256(&data) != self.content_sha256
        {
            bail!("export document `{relative}` changed since inventory");
        }
        Ok(data)
    }
}

pub(crate) enum ArchiveDocuments<'a> {
    Memory(&'a HashMap<String, Vec<u8>>),
    Files {
        snapshots: &'a HashMap<String, ArchiveFileSnapshot>,
        root: &'a Path,
    },
    /// Lazy inventory-backed documents with an in-memory overlay for explicit
    /// project documents (such as the live snapshot that export already read).
    FilesWithInline {
        snapshots: &'a HashMap<String, ArchiveFileSnapshot>,
        root: &'a Path,
        inline: &'a HashMap<String, &'a [u8]>,
    },
}

impl<'a> ArchiveDocuments<'a> {
    pub fn keys(&self) -> Box<dyn Iterator<Item = &String> + '_> {
        match self {
            Self::Memory(documents) => Box::new(documents.keys()),
            Self::Files { snapshots, .. } => Box::new(snapshots.keys()),
            Self::FilesWithInline { snapshots, inline, .. } => {
                Box::new(snapshots.keys().chain(inline.keys()))
            }
        }
    }

    pub fn contains_key(&self, path: &str) -> bool {
        match self {
            Self::Memory(documents) => documents.contains_key(path),
            Self::Files { snapshots, .. } => snapshots.contains_key(path),
            Self::FilesWithInline { snapshots, inline, .. } => {
                snapshots.contains_key(path) || inline.contains_key(path)
            }
        }
    }

    /// Inventory identity without loading a numerical payload into memory.
    pub fn identity(&self, path: &str) -> Option<ArchiveFileSnapshot> {
        match self {
            Self::Memory(documents) => documents
                .get(path)
                .map(|data| ArchiveFileSnapshot::from_bytes(data)),
            Self::Files { snapshots, .. } => snapshots.get(path).cloned(),
            Self::FilesWithInline { snapshots, inline, .. } => inline
                .get(path)
                .map(|data| ArchiveFileSnapshot::from_bytes(data))
                .or_else(|| snapshots.get(path).cloned()),
        }
    }

    /// The caller's explicit typed role determines whether bytes are parsed.
    /// Filename extensions do not activate a structural JSON interpretation.
    pub fn read(&self, path: &str) -> Result<Option<Cow<'a, [u8]>>> {
        self.read_with_limit(path, None)
    }

    pub fn read_with_limit(&self, path: &str, max_bytes: Option<u64>) -> Result<Option<Cow<'a, [u8]>>> {
        let read_file = |snapshots: &HashMap<String, ArchiveFileSnapshot>, root: &Path| {
            snapshots.get(path).map(|snapshot| {
                let bytes = match max_bytes {
                    Some(limit) => snapshot.read_bounded(root, path, limit),
                    None => snapshot.read_control(root, path),
                };
                bytes.map(Cow::Owned)
                    .with_context(|| format!("reading planned archive document `{path}`"))
            }).transpose()
        };
        let data = match self {
            Self::Memory(documents) => documents.get(path).map(|data| Cow::Borrowed(data.as_slice())),
            Self::Files { snapshots, root } => read_file(snapshots, root)?,
            Self::FilesWithInline { snapshots, root, inline } => match inline.get(path) {
                Some(&data) => Some(Cow::Borrowed(data)),
                None => read_file(snapshots, root)?,
            },
        };
        if let (Some(limit), Some(data)) = (max_bytes, &data) {
            if data.len() as u64 > limit {
                bail!("archive document `{path}` exceeds its {limit}-byte limit");
            }
        }
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lazy_read_rejects_changed_missing_and_oversized_control_sources() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("control.json");
        std::fs::write(&path, b"{\"version\":1}").unwrap();
        let snapshot = ArchiveFileSnapshot::capture(&path).unwrap();
        assert_eq!(
            snapshot
                .read_control(directory.path(), "control.json")
                .unwrap(),
            b"{\"version\":1}"
        );
        std::fs::write(&path, b"{\"version\":2}").unwrap();
        assert!(snapshot
            .read_control(directory.path(), "control.json")
            .is_err());
        std::fs::remove_file(&path).unwrap();
        assert!(snapshot
            .read_control(directory.path(), "control.json")
            .is_err());
        let oversized = ArchiveFileSnapshot {
            byte_count: MAX_CONTROL_DOCUMENT_BYTES + 1,
            content_sha256: snapshot.content_sha256,
        };
        assert!(oversized
            .read_control(directory.path(), "control.json")
            .is_err());
    }
    #[test]
    fn lazy_file_inventory_supports_inline_project_document_overlay() {
        let directory = tempfile::tempdir().unwrap();
        let relative = "runs/run-1/artifacts/eigen/spectrum.v2.json";
        let path = directory.path().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"spectrum").unwrap();
        let snapshots = HashMap::from([(
            relative.to_string(),
            ArchiveFileSnapshot::capture(&path).unwrap(),
        )]);
        let inline = HashMap::from([(
            "project/current_live_snapshot.json".to_string(),
            b"snapshot".as_slice(),
        )]);
        let documents = ArchiveDocuments::FilesWithInline {
            snapshots: &snapshots,
            root: directory.path(),
            inline: &inline,
        };

        assert_eq!(documents.keys().count(), 2);
        assert!(documents.contains_key("project/current_live_snapshot.json"));
        assert_eq!(
            documents
                .read("project/current_live_snapshot.json")
                .unwrap()
                .unwrap()
                .as_ref(),
            b"snapshot"
        );
        assert_eq!(
            documents.read(relative).unwrap().unwrap().as_ref(),
            b"spectrum"
        );
    }

}
