use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

/// 保存 ERD 的 `agent_did` 原值，校验 DID 语法但不解析身份或验证控制权。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AgentDid(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("invalid agent DID syntax")]
pub struct InvalidAgentDid;

impl AgentDid {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for AgentDid {
    type Error = InvalidAgentDid;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let (method, identifier) = value
            .strip_prefix("did:")
            .and_then(|did| did.split_once(':'))
            .ok_or(InvalidAgentDid)?;

        if method.is_empty()
            || !method
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            || !valid_method_identifier(identifier)
        {
            return Err(InvalidAgentDid);
        }

        Ok(Self(value))
    }
}

impl From<AgentDid> for String {
    fn from(did: AgentDid) -> Self {
        did.0
    }
}

fn valid_method_identifier(identifier: &str) -> bool {
    if identifier.is_empty() || identifier.ends_with(':') {
        return false;
    }

    // Agent 以裸 DID 为键。路径、查询参数和片段属于 DID URL。
    let mut bytes = identifier.bytes();
    while let Some(byte) = bytes.next() {
        match byte {
            b'%' => {
                if !bytes.next().is_some_and(|b| b.is_ascii_hexdigit())
                    || !bytes.next().is_some_and(|b| b.is_ascii_hexdigit())
                {
                    return false;
                }
            }
            b':' | b'.' | b'-' | b'_' => {}
            byte if byte.is_ascii_alphanumeric() => {}
            _ => return false,
        }
    }
    true
}

// UUID 共享存储表示，独立类型阻止调用方混用不同领域标识。
macro_rules! uuid_id {
    ($name:ident) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl From<Uuid> for $name {
            fn from(value: Uuid) -> Self {
                Self(value)
            }
        }

        impl From<$name> for Uuid {
            fn from(value: $name) -> Self {
                value.0
            }
        }
    };
}

uuid_id!(UserId);
uuid_id!(DeviceId);
uuid_id!(TaskId);
uuid_id!(ConversationId);
uuid_id!(ExecutionId);
uuid_id!(ProjectId);
uuid_id!(QuestionId);
uuid_id!(QuestionBatchId);
