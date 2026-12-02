//! Coffre du portefeuille : phrase de récupération chiffrée et comptes.
//!
//! - Une phrase de 12 mots (BIP-39) est créée à la première ouverture. Elle
//!   seule permet de tout restaurer sur un autre poste.
//! - Compte `i` = clé Ed25519 de `BLAKE3-derive_key(DERIVATION, graine ‖ i)`,
//!   `graine` étant la graine BIP-39 de la phrase, sans phrase secrète.
//! - `portefeuille.json` garde la phrase chiffrée (Argon2id +
//!   XChaCha20-Poly1305), les libellés des comptes et l'adresse du nœud.

use anyhow::{Context, Result, anyhow, bail};
use leyomi_crypto::KeyPair;
use leyomi_keystore::keyfile::{Kdf, Sealed, write_private};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const VAULT_FILE: &str = "portefeuille.json";
pub const DERIVATION: &str = "Leyomi portefeuille v1 compte ed25519";
/// Nœud par défaut : l'API d'un nœud local.
pub const DEFAULT_NODE: &str = "127.0.0.1:8545";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Vault {
    pub version: u8,
    pub node: String,
    pub phrase: Sealed,
    pub accounts: Vec<AccountEntry>,
    /// Carnet d'adresses.
    #[serde(default)]
    pub contacts: Vec<Contact>,
    /// Nœuds de secours, essayés dans l'ordre si le principal est en retard
    /// ou injoignable.
    #[serde(default)]
    pub backup_nodes: Vec<String>,
    /// Basculer seul vers un nœud de secours.
    #[serde(default)]
    pub auto_failover: bool,
    /// La phrase a-t-elle été vérifiée (trois mots redemandés) ?
    #[serde(default)]
    pub phrase_verified: bool,
    /// Verrouillage automatique, en minutes (0 : jamais ; absent : 15).
    #[serde(default)]
    pub lock_minutes: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contact {
    pub name: String,
    pub address: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AccountEntry {
    pub label: String,
}

/// Nouvelle phrase de 12 mots, tirée de l'aléa du système.
pub fn new_phrase() -> Result<String> {
    let mut entropy = [0u8; 16];
    OsRng.fill_bytes(&mut entropy);
    Ok(bip39::Mnemonic::from_entropy(&entropy)
        .map_err(|e| anyhow!("{e}"))?
        .to_string())
}

/// Graine BIP-39 d'une phrase ; refuse une phrase invalide (mot inconnu,
/// somme de contrôle fausse).
pub fn seed_of(phrase: &str) -> Result<[u8; 64]> {
    let words: Vec<&str> = phrase.split_whitespace().collect();
    let normalized = words.join(" ").to_lowercase();
    let mnemonic = bip39::Mnemonic::parse_normalized(&normalized)
        .map_err(|_| anyhow!("phrase de récupération invalide"))?;
    if mnemonic.word_count() != 12 {
        bail!("la phrase doit compter 12 mots");
    }
    Ok(mnemonic.to_seed(""))
}

/// Clé du compte `index`.
pub fn derive_account(seed: &[u8; 64], index: u32) -> KeyPair {
    let mut input = seed.to_vec();
    input.extend_from_slice(&index.to_le_bytes());
    KeyPair::from_secret_bytes(&blake3::derive_key(DERIVATION, &input))
}

pub fn path(dir: &Path) -> PathBuf {
    dir.join(VAULT_FILE)
}

impl Vault {
    pub fn create(phrase: &str, password: &str, kdf: Kdf) -> Result<Self> {
        seed_of(phrase)?;
        if password.chars().count() < 8 {
            bail!("le mot de passe doit faire au moins 8 caractères");
        }
        Ok(Self {
            version: 1,
            node: DEFAULT_NODE.to_owned(),
            phrase: Sealed::seal(phrase.trim().as_bytes(), password, kdf)?,
            accounts: vec![AccountEntry {
                label: "Compte principal".into(),
            }],
            contacts: Vec::new(),
            backup_nodes: Vec::new(),
            auto_failover: false,
            phrase_verified: false,
            lock_minutes: None,
        })
    }

    pub fn load(dir: &Path) -> Result<Option<Self>> {
        let p = path(dir);
        if !p.exists() {
            return Ok(None);
        }
        let text =
            std::fs::read_to_string(&p).with_context(|| format!("lecture de {}", p.display()))?;
        Ok(Some(
            serde_json::from_str(&text).context("portefeuille illisible")?,
        ))
    }

    /// Enregistre de façon atomique : fichier temporaire, puis renommage. Une
    /// coupure pendant l'écriture laisse l'ancien fichier intact.
    pub fn save(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join(format!("{VAULT_FILE}.tmp"));
        if tmp.exists() {
            std::fs::remove_file(&tmp)?;
        }
        write_private(&tmp, serde_json::to_string_pretty(self)?.as_bytes())?;
        std::fs::rename(&tmp, path(dir)).context("enregistrement du portefeuille")?;
        Ok(())
    }

    /// Déchiffre la phrase et renvoie la graine.
    pub fn unlock(&self, password: &str) -> Result<[u8; 64]> {
        let bytes = self
            .phrase
            .open(password)
            .map_err(|_| anyhow!("mot de passe incorrect"))?;
        let phrase = String::from_utf8(bytes).map_err(|_| anyhow!("phrase illisible"))?;
        seed_of(&phrase)
    }

    /// Change le mot de passe : la phrase est déchiffrée puis scellée à
    /// nouveau. La phrase, donc les comptes, ne changent pas.
    pub fn change_password(&mut self, old: &str, new: &str, kdf: Kdf) -> Result<()> {
        if new.chars().count() < 8 {
            bail!("le mot de passe doit faire au moins 8 caractères");
        }
        let phrase = self.reveal(old)?;
        self.phrase = Sealed::seal(phrase.as_bytes(), new, kdf)?;
        Ok(())
    }

    /// La phrase en clair, pour la noter à nouveau.
    pub fn reveal(&self, password: &str) -> Result<String> {
        let bytes = self
            .phrase
            .open(password)
            .map_err(|_| anyhow!("mot de passe incorrect"))?;
        String::from_utf8(bytes).map_err(|_| anyhow!("phrase illisible"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leyomi_keystore::keyfile::DEFAULT_KDF;

    const FAST: Kdf = Kdf {
        m_cost_kib: 8,
        t_cost: 1,
        p_cost: 1,
    };

    #[test]
    fn change_password_keeps_phrase_and_old_files_load() {
        let phrase = new_phrase().unwrap();
        let mut v = Vault::create(&phrase, "ancien-mdp", FAST).unwrap();
        assert!(v.change_password("faux-mdp", "nouveau-mdp", FAST).is_err());
        assert!(v.change_password("ancien-mdp", "court", FAST).is_err());
        v.change_password("ancien-mdp", "nouveau-mdp", FAST)
            .unwrap();
        assert!(v.unlock("ancien-mdp").is_err());
        assert_eq!(v.reveal("nouveau-mdp").unwrap(), phrase);
        // Un fichier de la version 0.1 (sans carnet ni réglages) se lit encore.
        let mut json = serde_json::to_value(&v).unwrap();
        for k in [
            "contacts",
            "backup_nodes",
            "auto_failover",
            "phrase_verified",
            "lock_minutes",
        ] {
            json.as_object_mut().unwrap().remove(k);
        }
        let old: Vault = serde_json::from_value(json).unwrap();
        assert!(old.contacts.is_empty() && !old.phrase_verified && old.lock_minutes.is_none());
    }

    #[test]
    fn phrase_and_derivation_are_deterministic() {
        let phrase = new_phrase().unwrap();
        assert_eq!(phrase.split_whitespace().count(), 12);
        let seed = seed_of(&phrase).unwrap();
        // Espaces et majuscules en trop ne changent rien.
        let messy = format!("  {}  ", phrase.to_uppercase().replace(' ', "   "));
        assert_eq!(seed_of(&messy).unwrap(), seed);
        assert_eq!(
            derive_account(&seed, 0).public_key(),
            derive_account(&seed, 0).public_key()
        );
        assert_ne!(
            derive_account(&seed, 0).public_key(),
            derive_account(&seed, 1).public_key()
        );
        assert!(seed_of("pas une vraie phrase du tout").is_err());
        let _ = DEFAULT_KDF;
    }

    #[test]
    fn vault_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let phrase = new_phrase().unwrap();
        assert!(Vault::create(&phrase, "court", FAST).is_err());
        let v = Vault::create(&phrase, "motdepasse", FAST).unwrap();
        v.save(dir.path()).unwrap();
        // Un second enregistrement remplace le premier.
        v.save(dir.path()).unwrap();
        let back = Vault::load(dir.path()).unwrap().unwrap();
        assert_eq!(
            back.unlock("motdepasse").unwrap(),
            seed_of(&phrase).unwrap()
        );
        assert!(back.unlock("mauvais").is_err());
        assert_eq!(back.reveal("motdepasse").unwrap(), phrase);
    }
}
