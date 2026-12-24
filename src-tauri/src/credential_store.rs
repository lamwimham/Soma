//! 平台凭据存储：秘密放系统钥匙串/凭据管理器，范围元数据留在本进程。
//!
//! 只有桌面宿主使用这个适配器；核心与传输层仍然只看到凭据代理，看不到秘密。
//! 这里不实现自定义加密或文件格式，避免与平台保护机制并存的概念。

use std::collections::HashMap;
use std::sync::RwLock;

use agent_core::credentials::{
    CredentialCatalog, CredentialError, CredentialReference, CredentialScope, CredentialSecret,
};
use agent_infra::credentials::CredentialSecretStore;
use uuid::Uuid;
use zeroize::Zeroizing;

/// 用一个平台凭据条目保存模型 API key；条目按稳定的凭据 ID 命名。
pub struct KeyringCredentialStore {
    service: String,
    scopes: RwLock<HashMap<Uuid, CredentialScope>>,
}

impl KeyringCredentialStore {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
            scopes: RwLock::new(HashMap::new()),
        }
    }

    /// 启动时重建内存中的范围元数据；秘密本身只存在于平台存储。
    pub fn store(
        &self,
        reference: &CredentialReference,
        secret: &CredentialSecret,
    ) -> Result<(), CredentialError> {
        let value = secret.expose_to_vault(|bytes| {
            std::str::from_utf8(bytes)
                .map(str::to_owned)
                .map_err(|_| CredentialError::InvalidCredential)
        })?;
        self.entry(reference.id())?
            .set_password(&value)
            .map_err(|_| CredentialError::CredentialUnavailable)
    }

    pub fn load(
        &self,
        reference: &CredentialReference,
    ) -> Result<Zeroizing<Vec<u8>>, CredentialError> {
        let value = self
            .entry(reference.id())?
            .get_password()
            .map_err(|_| CredentialError::CredentialUnavailable)?;
        Ok(Zeroizing::new(value.into_bytes()))
    }

    fn entry(&self, id: Uuid) -> Result<keyring::Entry, CredentialError> {
        keyring::Entry::new(&self.service, &id.to_string())
            .map_err(|_| CredentialError::CredentialUnavailable)
    }
}

impl CredentialCatalog for KeyringCredentialStore {
    fn register(&self, reference: &CredentialReference) -> Result<(), CredentialError> {
        self.scopes
            .write()
            .map_err(|_| CredentialError::CredentialUnavailable)?
            .insert(reference.id(), reference.scope().clone());
        Ok(())
    }

    fn load_scope(&self, id: Uuid) -> Result<CredentialScope, CredentialError> {
        self.scopes
            .read()
            .map_err(|_| CredentialError::CredentialUnavailable)?
            .get(&id)
            .cloned()
            .ok_or(CredentialError::CredentialUnavailable)
    }

    fn validate_reference(
        &self,
        reference: &CredentialReference,
        scope: &CredentialScope,
    ) -> Result<(), CredentialError> {
        let stored = self.load_scope(reference.id())?;
        if reference.scope() != scope || &stored != scope {
            return Err(CredentialError::ScopeMismatch);
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl CredentialSecretStore for KeyringCredentialStore {
    async fn resolve(&self, id: Uuid) -> Result<Zeroizing<Vec<u8>>, CredentialError> {
        let value = self
            .entry(id)?
            .get_password()
            .map_err(|_| CredentialError::CredentialUnavailable)?;
        Ok(Zeroizing::new(value.into_bytes()))
    }

    fn store_secret(
        &self,
        reference: &CredentialReference,
        secret: &CredentialSecret,
    ) -> Result<(), CredentialError> {
        KeyringCredentialStore::store(self, reference, secret)
    }

    fn load_secret(
        &self,
        reference: &CredentialReference,
    ) -> Result<Zeroizing<Vec<u8>>, CredentialError> {
        KeyringCredentialStore::load(self, reference)
    }
}
