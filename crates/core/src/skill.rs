use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
// 反序列化复用同一构造校验，避免路径片段绕过目录名边界。
#[serde(try_from = "String", into = "String")]
pub struct SkillId(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillScope {
    User,
    Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillMetadata {
    pub id: SkillId,
    pub name: String,
    pub description: String,
    pub version: Option<String>,
    pub scope: SkillScope,
    pub source_path: String,
    pub content_digest: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("invalid skill id")]
pub struct InvalidSkillId;

impl TryFrom<String> for SkillId {
    type Error = InvalidSkillId;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        // 技能目录名会进入宿主索引，禁止路径片段和空字节避免伪造来源边界。
        if value.is_empty()
            || value == "."
            || value == ".."
            || value.contains('/')
            || value.contains('\\')
            || value.contains('\0')
        {
            return Err(InvalidSkillId);
        }
        Ok(Self(value))
    }
}

impl SkillId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<SkillId> for String {
    fn from(value: SkillId) -> Self {
        value.0
    }
}
