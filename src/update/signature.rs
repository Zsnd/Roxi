//! Detached publisher signatures. The release host supplies bytes, never keys.
//! Sign a canonical, domain-separated message, not serialized JSON.
use super::release::numbers;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
use std::time::{SystemTime, UNIX_EPOCH};

const KEYS: &[&str] = &[include_str!("../../assets/update-publisher.pub")];

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Attestation {
    sequence: u64,
    issued: u64,
    expires: u64,
    signature: String,
}

fn sequence(version: &str) -> Result<u64> {
    let [major, minor, patch] = numbers(version)?.map(u64::from);
    Ok(major << 32 | minor << 16 | patch)
}

fn installed_sequence(version: &str) -> Result<u64> {
    sequence(version.split_once('-').map_or(version, |(base, _)| base))
}

impl Attestation {
    fn message(&self, version: &str, size: u64, hash: &str) -> String {
        format!(
            "Roxi-Update-1\nwindows-x64\nRoxi-{version}-windows-x64.zip\n{size}\n{hash}\n{}\n{}\n{}\n",
            self.sequence, self.issued, self.expires
        )
    }

    fn check(&self, version: &str, size: u64, hash: &str, now: u64, keys: &[&str]) -> Result<()> {
        ensure!(
            self.sequence == sequence(version)?
                && self.sequence >= installed_sequence(env!("CARGO_PKG_VERSION"))?,
            "更新签名的版本序号无效"
        );
        ensure!(
            self.issued <= now.saturating_add(300)
                && self.expires > now
                && self.expires > self.issued
                && self.expires - self.issued <= 365 * 86400,
            "更新签名不在有效期内"
        );
        let signature = STANDARD.decode(&self.signature).context("签名编码无效")?;
        let message = self.message(version, size, hash);
        ensure!(
            keys.iter()
                .any(|key| STANDARD
                    .decode(key.trim())
                    .is_ok_and(
                        |bytes| UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, bytes)
                            .verify(message.as_bytes(), &signature)
                            .is_ok()
                    )),
            "发布者签名校验失败"
        );
        Ok(())
    }
}

pub(super) fn verify(version: &str, size: u64, hash: &str, raw: &[u8]) -> Result<()> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    serde_json::from_slice::<Attestation>(raw)
        .context("更新签名格式错误")?
        .check(version, size, hash, now, KEYS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::{
        rand::SystemRandom,
        signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
    };
    #[test]
    fn only_the_installed_version_may_have_a_prerelease_suffix() -> Result<()> {
        assert_eq!(installed_sequence("1.2.3-rc.1")?, sequence("1.2.3")?);
        assert!(sequence("1.2.3-rc.1").is_err());
        Ok(())
    }
    #[test]
    fn publisher_binds_release_and_rejects_expiry_rollback_and_wrong_key() -> Result<()> {
        let rng = SystemRandom::new();
        let alg = &ECDSA_P256_SHA256_FIXED_SIGNING;
        let pk = EcdsaKeyPair::generate_pkcs8(alg, &rng).unwrap();
        let signer = EcdsaKeyPair::from_pkcs8(alg, pk.as_ref(), &rng).unwrap();
        let new_key = STANDARD.encode(signer.public_key().as_ref());
        let rotated = &[KEYS[0], new_key.as_str()];
        let mut s = Attestation {
            sequence: sequence("9.1.1")?,
            issued: 1000,
            expires: 2000,
            signature: String::new(),
        };
        let sign = |a: &mut Attestation| {
            a.signature = STANDARD.encode(
                signer
                    .sign(&rng, a.message("9.1.1", 99, "abc").as_bytes())
                    .unwrap()
                    .as_ref(),
            );
        };
        sign(&mut s);
        s.check("9.1.1", 99, "abc", 1500, rotated)?;
        assert!(s.check("9.1.1", 99, "abc", 1500, KEYS).is_err());
        assert!(s.check("9.1.1", 98, "abc", 1500, rotated).is_err());
        assert!(s.check("9.1.1", 99, "bad", 1500, rotated).is_err());
        assert!(s.check("9.1.1", 99, "abc", 2000, rotated).is_err());
        assert!(s.check("9.1.1", 99, "abc", 600, rotated).is_err());
        s.sequence = sequence("1.0.6")?;
        sign(&mut s);
        assert!(s.check("9.1.1", 99, "abc", 1500, rotated).is_err());
        assert!(s.check("1.0.6", 99, "abc", 1500, rotated).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "Checks a locally signed release ZIP, without extracting or executing it."]
    fn verify_packaged_windows_signature() -> Result<()> {
        use sha2::{Digest, Sha256};
        if std::env::var_os("ROXI_TEST_UPGRADE").is_none() {
            return Ok(());
        }
        let version = env!("CARGO_PKG_VERSION");
        let base = format!("dist/Roxi-{version}-windows-x64.zip");
        let zip = std::fs::read(&base)?;
        let raw = std::fs::read(format!("{base}.sig"))?;
        let hash = format!("{:x}", Sha256::digest(&zip));
        verify(version, zip.len() as u64, &hash, &raw)
    }
}
