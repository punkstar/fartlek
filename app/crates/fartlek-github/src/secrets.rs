//! Saving the token of the fallback action as a repository's secret (GH-50 to GH-56).

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use crypto_box::PublicKey;
use crypto_box::aead::OsRng;
use fartlek_core::{Repository, Secret, Target};
use reqwest::Method;
use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::json;

use crate::client::on;
use crate::{Error, GitHub, Result};

/// The name that the fallback action's documentation gives the secret.
pub const CHECK_TOKEN_SECRET: &str = "RUNNER_CHECK_TOKEN";

/// What a repository's secrets are encrypted with. Only GitHub can open them again.
pub struct EncryptionKey {
    id: String,
    key: PublicKey,
}

impl EncryptionKey {
    fn encrypt(&self, secret: &Secret) -> Result<String> {
        let sealed = self.key.seal(&mut OsRng, secret.expose().as_bytes());
        let sealed =
            sealed.map_err(|_| Error::Failed("the secret was not encrypted".to_owned()))?;
        Ok(BASE64_STANDARD.encode(sealed))
    }
}

impl GitHub {
    /// The same GitHub, as whoever has this token sees it.
    pub fn with_token(&self, token: &Secret) -> Result<Self> {
        let token = Secret::new(token.expose().to_owned()).ok_or(Error::BadToken)?;
        let wire = self.wire.with_token(token)?;
        Ok(Self { wire })
    }

    /// The key that this repository's secrets have to be encrypted with (GH-54).
    pub async fn encryption_key(&self, repository: &Repository) -> Result<EncryptionKey> {
        #[derive(Deserialize)]
        struct KeyAnswer {
            key_id: String,
            key: String,
        }
        let call = on(
            Method::GET,
            &target(repository),
            "/actions/secrets/public-key",
        );
        let answer: KeyAnswer = self.wire.ask(&call).await?;
        let key = BASE64_STANDARD.decode(&answer.key).ok();
        let key = key.and_then(|key| <[u8; 32]>::try_from(key).ok());
        let key = key.ok_or(Error::Nonsense("has a key that cannot be one"))?;
        Ok(EncryptionKey {
            id: answer.key_id,
            key: key.into(),
        })
    }

    /// Whether the repository has the fallback action's secret. Ask for the key first: if that works, a
    /// "not found" here is about the secret, and not about the repository.
    pub async fn has_check_token(&self, repository: &Repository) -> Result<bool> {
        let call = on(Method::GET, &target(repository), &secret_path());
        match self.wire.ask::<IgnoredAny>(&call).await {
            Ok(_) => Ok(true),
            Err(Error::NotFound { .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Saves the fallback action's token as the repository's secret, in place of one that is there.
    pub async fn save_check_token(
        &self,
        repository: &Repository,
        key: &EncryptionKey,
        token: &Secret,
    ) -> Result<()> {
        let mut call = on(Method::PUT, &target(repository), &secret_path());
        call.body = Some(json!({
            "encrypted_value": key.encrypt(token)?,
            "key_id": key.id,
        }));
        self.wire.tell(&call).await
    }

    /// Makes sure that the token may list the runners of a target, which is all that the fallback action
    /// does with it (GH-53).
    pub async fn can_list_runners(&self, target: &Target) -> Result<()> {
        let call = on(Method::GET, target, "/actions/runners?per_page=1");
        self.wire.ask::<IgnoredAny>(&call).await?;
        Ok(())
    }
}

fn target(repository: &Repository) -> Target {
    repository.clone().into()
}

fn secret_path() -> String {
    format!("/actions/secrets/{CHECK_TOKEN_SECRET}")
}
