//! 本地凭据存储：秘密存放在应用数据目录的 0600 文件，范围元数据留在本进程。
//!
//! macOS/Windows 钥匙串访问可能弹出系统授权；Soma 不再调用平台钥匙串。
//! 只有桌面宿主使用这个适配器；核心与传输层仍然只看到凭据代理，看不到秘密。

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use agent_core::credentials::{
    CredentialCatalog, CredentialError, CredentialReference, CredentialScope, CredentialSecret,
};
use agent_infra::credentials::CredentialSecretStore;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::private_file;

const CREDENTIAL_FILE: &str = "credentials.json";

/// 用本地受限权限文件保存模型 API key；条目按稳定的凭据 ID 命名。
pub struct LocalCredentialStore {
    path: PathBuf,
    scopes: RwLock<HashMap<Uuid, CredentialScope>>,
    file_lock: Mutex<()>,
}

impl LocalCredentialStore {
    pub fn new(data_directory: impl AsRef<Path>) -> Self {
        Self {
            path: data_directory.as_ref().join(CREDENTIAL_FILE),
            scopes: RwLock::new(HashMap::new()),
            file_lock: Mutex::new(()),
        }
    }

    /// 将 API key 写入本地凭据文件，文件权限固定为 0600（Unix）。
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
        let _guard = self
            .file_lock
            .lock()
            .map_err(|_| CredentialError::CredentialUnavailable)?;
        let mut secrets = self.read_secrets()?;
        secrets.insert(reference.id().to_string(), value);
        self.write_secrets(&secrets)
    }

    pub fn load(
        &self,
        reference: &CredentialReference,
    ) -> Result<Zeroizing<Vec<u8>>, CredentialError> {
        let _guard = self
            .file_lock
            .lock()
            .map_err(|_| CredentialError::CredentialUnavailable)?;
        let secrets = self.read_secrets()?;
        let value = secrets
            .get(&reference.id().to_string())
            .ok_or(CredentialError::CredentialUnavailable)?;
        Ok(Zeroizing::new(value.as_bytes().to_vec()))
    }

    fn read_secrets(&self) -> Result<BTreeMap<String, String>, CredentialError> {
        match fs::read(&self.path) {
            Ok(body) if body.is_empty() => Ok(BTreeMap::new()),
            Ok(body) => {
                serde_json::from_slice(&body).map_err(|_| CredentialError::CredentialUnavailable)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(_) => Err(CredentialError::CredentialUnavailable),
        }
    }

    fn write_secrets(&self, secrets: &BTreeMap<String, String>) -> Result<(), CredentialError> {
        let body =
            serde_json::to_vec(secrets).map_err(|_| CredentialError::CredentialUnavailable)?;
        private_file::write_private(&self.path, &body)
            .map_err(|_| CredentialError::CredentialUnavailable)
    }
}

impl CredentialCatalog for LocalCredentialStore {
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
impl CredentialSecretStore for LocalCredentialStore {
    async fn resolve(&self, id: Uuid) -> Result<Zeroizing<Vec<u8>>, CredentialError> {
        let _guard = self
            .file_lock
            .lock()
            .map_err(|_| CredentialError::CredentialUnavailable)?;
        let secrets = self.read_secrets()?;
        let value = secrets
            .get(&id.to_string())
            .ok_or(CredentialError::CredentialUnavailable)?;
        Ok(Zeroizing::new(value.as_bytes().to_vec()))
    }

    fn store_secret(
        &self,
        reference: &CredentialReference,
        secret: &CredentialSecret,
    ) -> Result<(), CredentialError> {
        LocalCredentialStore::store(self, reference, secret)
    }

    fn load_secret(
        &self,
        reference: &CredentialReference,
    ) -> Result<Zeroizing<Vec<u8>>, CredentialError> {
        LocalCredentialStore::load(self, reference)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_file_round_trips_and_is_private() {
        let directory = std::env::temp_dir().join(format!("soma-credentials-{}", Uuid::new_v4()));
        let store = LocalCredentialStore::new(&directory);
        assert!(store.read_secrets().unwrap().is_empty());

        let secrets = BTreeMap::from([("credential-id".to_owned(), "sk-secret".to_owned())]);
        store.write_secrets(&secrets).unwrap();
        assert_eq!(store.read_secrets().unwrap(), secrets);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(directory.join(CREDENTIAL_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&directory);
    }
}
