use agent_core::skill::{InvalidSkillId, SkillId, SkillMetadata, SkillScope};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

const MAX_SCAN_DEPTH: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillRoot {
    pub scope: SkillScope,
    pub directory: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SkillParseError {
    #[error("skill file is not UTF-8")]
    InvalidUtf8,
    #[error("skill frontmatter is missing or malformed")]
    InvalidFrontmatter,
    #[error("skill frontmatter field is missing: {0}")]
    MissingField(&'static str),
    #[error("skill frontmatter field is duplicated: {0}")]
    DuplicateField(String),
    #[error("skill frontmatter field is unsupported: {0}")]
    UnsupportedField(String),
    #[error("skill id is invalid")]
    InvalidId(#[from] InvalidSkillId),
    #[error("skill source path is outside its configured root")]
    OutsideRoot,
    #[error("skill source path has no parent directory")]
    MissingParent,
}

#[derive(Debug, Error)]
pub enum SkillDiscoveryError {
    #[error("failed to read skill source {path}: {source}")]
    ReadDirectory {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to read skill file {path}: {source}")]
    ReadFile {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("skill id is defined more than once: {0}")]
    DuplicateId(String),
    #[error(transparent)]
    Parse(#[from] SkillParseError),
}

pub fn parse_skill_file(
    scope: SkillScope,
    root: &Path,
    path: &Path,
    contents: &[u8],
) -> Result<SkillMetadata, SkillParseError> {
    let text = std::str::from_utf8(contents).map_err(|_| SkillParseError::InvalidUtf8)?;
    // 先规范化根目录和文件路径，再解析不可信的技能元数据，确保来源始终可追溯。
    let canonical_root = root
        .canonicalize()
        .map_err(|_| SkillParseError::OutsideRoot)?;
    let canonical_path = path
        .canonicalize()
        .map_err(|_| SkillParseError::OutsideRoot)?;
    if !canonical_path.starts_with(&canonical_root) {
        return Err(SkillParseError::OutsideRoot);
    }
    let parent = canonical_path
        .parent()
        .ok_or(SkillParseError::MissingParent)?;
    let id = SkillId::try_from(
        parent
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or(SkillParseError::MissingParent)?
            .to_owned(),
    )?;
    let (frontmatter, _) = split_frontmatter(text)?;
    let fields = parse_fields(frontmatter)?;
    let name = fields
        .get("name")
        .cloned()
        .ok_or(SkillParseError::MissingField("name"))?;
    let description = fields
        .get("description")
        .cloned()
        .ok_or(SkillParseError::MissingField("description"))?;
    let digest = format!("sha256:{:x}", Sha256::digest(text.as_bytes()));

    Ok(SkillMetadata {
        id,
        name,
        description,
        version: fields.get("version").cloned(),
        scope,
        source_path: canonical_path.to_string_lossy().into_owned(),
        content_digest: digest,
    })
}

pub fn discover_skills(roots: &[SkillRoot]) -> Result<Vec<SkillMetadata>, SkillDiscoveryError> {
    let mut discovered = Vec::new();
    for root in roots {
        let canonical_root =
            root.directory
                .canonicalize()
                .map_err(|source| SkillDiscoveryError::ReadDirectory {
                    path: root.directory.clone(),
                    source,
                })?;
        scan_directory(root, &canonical_root, 0, &mut discovered)?;
    }

    // 先按稳定键排序，再统一检查冲突，避免目录遍历顺序决定生效的技能。
    discovered.sort_by(|left, right| {
        left.id
            .as_str()
            .cmp(right.id.as_str())
            .then_with(|| left.scope.cmp(&right.scope))
            .then_with(|| left.source_path.cmp(&right.source_path))
    });
    let mut ids = BTreeSet::new();
    for skill in &discovered {
        if !ids.insert(skill.id.as_str().to_owned()) {
            return Err(SkillDiscoveryError::DuplicateId(
                skill.id.as_str().to_owned(),
            ));
        }
    }
    Ok(discovered)
}

fn scan_directory(
    root: &SkillRoot,
    directory: &Path,
    depth: usize,
    discovered: &mut Vec<SkillMetadata>,
) -> Result<(), SkillDiscoveryError> {
    if depth > MAX_SCAN_DEPTH {
        return Ok(());
    }
    let entries = fs::read_dir(directory).map_err(|source| SkillDiscoveryError::ReadDirectory {
        path: directory.to_owned(),
        source,
    })?;
    let mut entries = entries
        .map(|entry| {
            entry.map_err(|source| SkillDiscoveryError::ReadDirectory {
                path: directory.to_owned(),
                source,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    entries.retain(|entry| !entry.file_name().to_string_lossy().starts_with('.'));
    entries.sort_by_key(|entry| entry.file_name());

    let mut manifest_path = None;
    for entry in &entries {
        let kind = entry
            .file_type()
            .map_err(|source| SkillDiscoveryError::ReadDirectory {
                path: directory.to_owned(),
                source,
            })?;
        if entry.file_name() == "SKILL.md" && (kind.is_file() || kind.is_symlink()) {
            manifest_path = Some(entry.path());
            break;
        }
    }

    if let Some(path) = manifest_path {
        let contents = fs::read(&path).map_err(|source| SkillDiscoveryError::ReadFile {
            path: path.clone(),
            source,
        })?;
        discovered.push(parse_skill_file(root.scope, directory, &path, &contents)?);
        return Ok(());
    }

    for entry in entries {
        let kind = entry
            .file_type()
            .map_err(|source| SkillDiscoveryError::ReadDirectory {
                path: directory.to_owned(),
                source,
            })?;
        if !kind.is_dir() || kind.is_symlink() {
            continue;
        }
        scan_directory(root, &entry.path(), depth + 1, discovered)?;
    }
    Ok(())
}

fn split_frontmatter(text: &str) -> Result<(&str, &str), SkillParseError> {
    let Some(after_open) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return Err(SkillParseError::InvalidFrontmatter);
    };

    let mut offset = 0;
    for line in after_open.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']) == "---" {
            let body_start = offset + line.len();
            return Ok((&after_open[..offset], after_open[body_start..].trim_start()));
        }
        offset += line.len();
    }
    Err(SkillParseError::InvalidFrontmatter)
}

fn parse_fields(frontmatter: &str) -> Result<HashMap<String, String>, SkillParseError> {
    let mut fields = HashMap::new();
    for line in frontmatter.lines() {
        let Some((raw_key, raw_value)) = line.split_once(':') else {
            return Err(SkillParseError::InvalidFrontmatter);
        };
        let key = raw_key.trim().to_owned();
        if !matches!(key.as_str(), "name" | "description" | "version") {
            return Err(SkillParseError::UnsupportedField(key));
        }
        if fields.contains_key(&key) {
            return Err(SkillParseError::DuplicateField(key));
        }
        let value = raw_value.trim().trim_matches(['"', '\'']).trim().to_owned();
        if value.is_empty() {
            return Err(SkillParseError::InvalidFrontmatter);
        }
        fields.insert(key, value);
    }
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use super::{
        discover_skills, parse_skill_file, SkillDiscoveryError, SkillParseError, SkillRoot,
    };
    use agent_core::skill::{SkillId, SkillScope};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("soma-skill-test-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).expect("create test directory");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn write_skill(&self, relative_directory: &str, contents: &str) -> PathBuf {
            let directory = self.path().join(relative_directory);
            fs::create_dir_all(&directory).expect("create skill directory");
            let manifest = directory.join("SKILL.md");
            fs::write(&manifest, contents).expect("write skill manifest");
            manifest
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn parses_metadata_without_exposing_the_instruction_body() {
        let root = TestDirectory::new();
        let manifest = root.write_skill(
            "dining-out",
            "---\nname: Dining out\ndescription: Find a quiet table\nversion: '2'\n---\nKeep the instructions private to the loaded context.\n",
        );

        let skill = parse_skill_file(
            SkillScope::User,
            root.path(),
            &manifest,
            &fs::read(&manifest).expect("read fixture"),
        )
        .expect("parse valid skill");

        assert_eq!(skill.id.as_str(), "dining-out");
        assert_eq!(skill.name, "Dining out");
        assert_eq!(skill.description, "Find a quiet table");
        assert_eq!(skill.version.as_deref(), Some("2"));
        assert_eq!(skill.scope, SkillScope::User);
        assert!(skill.content_digest.starts_with("sha256:"));
        assert!(!skill.content_digest.contains("Keep the instructions"));
    }

    #[test]
    fn accepts_crlf_frontmatter_and_rejects_unsupported_authority_fields() {
        let root = TestDirectory::new();
        let manifest = root.write_skill(
            "valid",
            "---\r\nname: Valid\r\ndescription: CRLF source\r\n---\r\nBody\r\n",
        );
        let contents = fs::read(&manifest).expect("read fixture");
        assert!(parse_skill_file(SkillScope::Project, root.path(), &manifest, &contents).is_ok());

        let invalid = root.write_skill(
            "invalid",
            "---\nname: Invalid\ndescription: Attempts to declare authority\npermissions: network\n---\n",
        );
        let contents = fs::read(&invalid).expect("read fixture");
        assert!(matches!(
            parse_skill_file(SkillScope::Project, root.path(), &invalid, &contents),
            Err(SkillParseError::UnsupportedField(field)) if field == "permissions"
        ));
    }

    #[test]
    fn discovers_nested_skills_in_stable_order_and_rejects_duplicate_ids() {
        let root = TestDirectory::new();
        root.write_skill("nested/zeta", "---\nname: Zeta\ndescription: Z\n---\n");
        root.write_skill("alpha", "---\nname: Alpha\ndescription: A\n---\n");
        let skills = discover_skills(&[SkillRoot {
            scope: SkillScope::Project,
            directory: root.path().to_owned(),
        }])
        .expect("discover valid skills");
        assert_eq!(skills[0].id.as_str(), "alpha");
        assert_eq!(skills[1].id.as_str(), "zeta");

        let other_scope = TestDirectory::new();
        other_scope.write_skill(
            "alpha",
            "---\nname: Alpha copy\ndescription: duplicate\n---\n",
        );
        let error = discover_skills(&[
            SkillRoot {
                scope: SkillScope::User,
                directory: other_scope.path().to_owned(),
            },
            SkillRoot {
                scope: SkillScope::Project,
                directory: root.path().to_owned(),
            },
        ])
        .expect_err("duplicate identifiers must be reported");
        assert!(matches!(error, SkillDiscoveryError::DuplicateId(id) if id == "alpha"));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_skill_manifest_symlinks_that_escape_the_configured_root() {
        use std::os::unix::fs::symlink;

        let root = TestDirectory::new();
        let outside = TestDirectory::new();
        let outside_manifest = outside.write_skill(
            "outside-skill",
            "---\nname: Outside\ndescription: Outside root\n---\n",
        );
        let skill_directory = root.path().join("linked-skill");
        fs::create_dir_all(&skill_directory).expect("create linked skill directory");
        let linked_manifest = skill_directory.join("SKILL.md");
        symlink(&outside_manifest, &linked_manifest).expect("create manifest symlink");

        let contents = fs::read(&linked_manifest).expect("read linked manifest fixture");
        assert!(matches!(
            parse_skill_file(
                SkillScope::Project,
                root.path(),
                &linked_manifest,
                &contents
            ),
            Err(SkillParseError::OutsideRoot)
        ));
        assert!(matches!(
            discover_skills(&[SkillRoot {
                scope: SkillScope::Project,
                directory: root.path().to_owned(),
            }]),
            Err(SkillDiscoveryError::Parse(SkillParseError::OutsideRoot))
        ));
    }

    #[test]
    fn skill_ids_reject_path_components() {
        assert!(SkillId::try_from("../secrets".to_owned()).is_err());
        assert!(SkillId::try_from("nested/skill".to_owned()).is_err());
        assert!(SkillId::try_from("valid-skill".to_owned()).is_ok());
        assert!(serde_json::from_str::<SkillId>("\"../secrets\"").is_err());
    }
}
