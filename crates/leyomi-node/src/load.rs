//! Test de charge (`leyomi-node load`) : crée des comptes, les approvisionne
//! depuis une clé financée, puis envoie des transactions à débit fixe et
//! mesure ce que la chaîne inclut réellement. Réseaux d'essai seulement.

use crate::client::http;
use anyhow::{Result, anyhow, bail};
use leyomi_core::{
    Address, Amount, MAX_BATCH_PAYMENTS, Payment, SignedTransaction, Transaction, TxBody, encode,
};
use leyomi_crypto::KeyPair;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// Transactions en attente au plus par émetteur dans la mempool d'un nœud
/// (`MAX_PER_SENDER` vaut 64) : on garde de la marge.
const MAX_IN_FLIGHT_PER_ACCOUNT: u64 = 32;
/// Montant de chaque envoi de charge : 0,000001 pièce.
const LOAD_AMOUNT: Amount = 1_000;

pub struct LoadConfig {
    pub api: SocketAddr,
    pub accounts: usize,
    pub fund_units: Amount,
    pub tps: u64,
    pub duration: Duration,
    pub workers: usize,
}

struct Chain {
    chain_id: String,
    base_fee: Amount,
}

fn chain(api: SocketAddr) -> Result<Chain> {
    let s = http(api, "GET", "/status", None)?;
    Ok(Chain {
        chain_id: s
            .get("chain_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        base_fee: s
            .get("base_fee_per_byte")
            .and_then(Value::as_str)
            .unwrap_or("0")
            .parse()?,
    })
}

fn height(api: SocketAddr) -> Result<u64> {
    let s = http(api, "GET", "/status", None)?;
    s.get("height")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("hauteur absente"))
}

fn account_nonce(api: SocketAddr, address: &Address) -> Result<(u64, bool, Amount)> {
    let a = http(api, "GET", &format!("/accounts/{address}"), None)?;
    let nonce = a.get("nonce").and_then(Value::as_u64).unwrap_or(0);
    let known = a.get("key_known").and_then(Value::as_bool).unwrap_or(false);
    let balance = a
        .get("balance")
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    Ok((nonce, known, balance))
}

/// Signe avec des frais égaux à deux fois le minimum actuel.
fn sign(
    c: &Chain,
    key: &KeyPair,
    nonce: u64,
    include_key: bool,
    body: TxBody,
) -> SignedTransaction {
    let mut tx = Transaction {
        chain_id: c.chain_id.clone(),
        sender: Address::from_public_key(&key.public_key()),
        nonce,
        fee: 0,
        body,
    };
    let len = Amount::try_from(encode(&tx.clone().sign(key, include_key)).len()).unwrap_or(0);
    tx.fee = c.base_fee.saturating_mul(len).saturating_mul(2);
    tx.sign(key, include_key)
}

fn submit(api: SocketAddr, stx: &SignedTransaction) -> Result<()> {
    let hex: String = encode(stx).iter().map(|b| format!("{b:02x}")).collect();
    http(api, "POST", "/transactions", Some(&json!({ "hex": hex })))?;
    Ok(())
}

/// Lance le test et affiche un résumé.
pub fn run(cfg: &LoadConfig, funder: &KeyPair) -> Result<()> {
    let n = u64::try_from(cfg.accounts).unwrap_or(u64::MAX);
    if n < 2 {
        bail!("il faut au moins 2 comptes");
    }
    // Chaque compte ne doit pas dépasser sa file dans la mempool pendant un bloc.
    let per_block = cfg.tps.saturating_mul(15);
    let needed = per_block.div_ceil(MAX_IN_FLIGHT_PER_ACCOUNT);
    if n < needed {
        bail!(
            "pour {} tx/s, utilisez au moins --accounts {needed}",
            cfg.tps
        );
    }
    let c = chain(cfg.api)?;
    let keys: Vec<KeyPair> = (0..cfg.accounts).map(|_| KeyPair::generate()).collect();
    let addrs: Vec<Address> = keys
        .iter()
        .map(|k| Address::from_public_key(&k.public_key()))
        .collect();

    // 1. Approvisionnement par lots de paiements.
    let funder_addr = Address::from_public_key(&funder.public_key());
    let (mut nonce, known, balance) = account_nonce(cfg.api, &funder_addr)?;
    let total = cfg.fund_units.saturating_mul(Amount::from(n));
    if balance < total {
        bail!("solde du financeur insuffisant : {balance} unités, {total} nécessaires");
    }
    println!("Approvisionnement de {n} comptes…");
    let mut include_key = !known;
    for chunk in addrs.chunks(MAX_BATCH_PAYMENTS) {
        nonce = nonce.saturating_add(1);
        let payments = chunk
            .iter()
            .map(|to| Payment {
                to: *to,
                amount: cfg.fund_units,
                memo: None,
            })
            .collect();
        let stx = sign(
            &c,
            funder,
            nonce,
            include_key,
            TxBody::BatchTransfer { payments },
        );
        include_key = false;
        submit(cfg.api, &stx)?;
    }
    let last = addrs
        .last()
        .copied()
        .ok_or_else(|| anyhow!("aucun compte"))?;
    let started_funding = Instant::now();
    loop {
        if account_nonce(cfg.api, &last)?.2 > 0 {
            break;
        }
        if started_funding.elapsed() > Duration::from_secs(300) {
            bail!("approvisionnement non inclus après 5 minutes");
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    println!(
        "Comptes approvisionnés. Charge : {} tx/s pendant {:?}.",
        cfg.tps, cfg.duration
    );

    // 2. Charge : des travailleurs signent et soumettent, un minuteur règle le débit.
    let start_height = height(cfg.api)?;
    let sent = Arc::new(AtomicU64::new(0));
    let failed = Arc::new(AtomicU64::new(0));
    let last_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let (job_tx, job_rx) = mpsc::sync_channel::<SignedTransaction>(cfg.workers.saturating_mul(4));
    let job_rx = Arc::new(Mutex::new(job_rx));
    let mut handles = Vec::new();
    for _ in 0..cfg.workers.max(1) {
        let (rx, sent, failed, last_error, api) = (
            Arc::clone(&job_rx),
            Arc::clone(&sent),
            Arc::clone(&failed),
            Arc::clone(&last_error),
            cfg.api,
        );
        handles.push(std::thread::spawn(move || {
            loop {
                let job = match rx.lock() {
                    Ok(r) => r.recv(),
                    Err(_) => break,
                };
                let Ok(stx) = job else { break };
                match submit(api, &stx) {
                    Ok(()) => sent.fetch_add(1, Ordering::Relaxed),
                    Err(e) => {
                        if let Ok(mut l) = last_error.lock() {
                            *l = Some(format!("{e:#}"));
                        }
                        failed.fetch_add(1, Ordering::Relaxed)
                    }
                };
            }
        }));
    }
    let mut nonces = vec![0u64; cfg.accounts];
    let started = Instant::now();
    let mut produced: u64 = 0;
    let mut next_report = Duration::from_secs(5);
    let mut i: usize = 0;
    while started.elapsed() < cfg.duration {
        let due = u64::try_from(started.elapsed().as_millis())
            .unwrap_or(u64::MAX)
            .saturating_mul(cfg.tps)
            / 1000;
        while produced < due {
            let (Some(key), Some(slot)) = (keys.get(i), nonces.get_mut(i)) else {
                break;
            };
            let to = addrs
                .get(i.saturating_add(1).checked_rem(cfg.accounts).unwrap_or(0))
                .copied()
                .unwrap_or(last);
            *slot = slot.saturating_add(1);
            let body = TxBody::Transfer {
                to,
                amount: LOAD_AMOUNT,
                memo: None,
            };
            let stx = sign(&c, key, *slot, *slot == 1, body);
            if job_tx.send(stx).is_err() {
                break;
            }
            produced = produced.saturating_add(1);
            i = i.saturating_add(1).checked_rem(cfg.accounts).unwrap_or(0);
        }
        if started.elapsed() >= next_report {
            println!(
                "{:>4} s · acceptées par le nœud {} · refusées {} · hauteur {}",
                started.elapsed().as_secs(),
                sent.load(Ordering::Relaxed),
                failed.load(Ordering::Relaxed),
                height(cfg.api).unwrap_or(0)
            );
            next_report = next_report.saturating_add(Duration::from_secs(5));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(job_tx);
    for h in handles {
        let _ = h.join();
    }

    // 3. Attente de l'inclusion, puis bilan sur les blocs produits.
    println!("Envoi terminé, attente de l'inclusion (30 s)…");
    std::thread::sleep(Duration::from_secs(30));
    let end_height = height(cfg.api)?;
    let count = end_height.saturating_sub(start_height).min(200);
    let recent = http(
        cfg.api,
        "GET",
        &format!("/blocks/recent?count={count}"),
        None,
    )?;
    let blocks: Vec<&Value> = recent
        .get("blocks")
        .and_then(Value::as_array)
        .map(|b| b.iter().collect())
        .unwrap_or_default();
    let included: u64 = blocks
        .iter()
        .filter_map(|b| b.get("transactions").and_then(Value::as_u64))
        .sum();
    // Durée mesurée entre le premier et le dernier bloc qui contiennent des
    // transactions : l'attente finale, à vide, ne compte pas.
    let times: Vec<u64> = blocks
        .iter()
        .filter(|b| b.get("transactions").and_then(Value::as_u64).unwrap_or(0) > 0)
        .filter_map(|b| b.get("timestamp_ms").and_then(Value::as_u64))
        .collect();
    let span_ms = match (times.iter().max(), times.iter().min()) {
        (Some(a), Some(b)) => a.saturating_sub(*b).max(1),
        _ => 1,
    };
    let max_block = blocks
        .iter()
        .filter_map(|b| b.get("transactions").and_then(Value::as_u64))
        .max()
        .unwrap_or(0);
    println!("— Bilan —");
    println!("transactions produites   : {produced}");
    println!(
        "acceptées par le nœud    : {}",
        sent.load(Ordering::Relaxed)
    );
    println!(
        "refusées                 : {}",
        failed.load(Ordering::Relaxed)
    );
    if let Ok(Some(e)) = last_error.lock().map(|l| l.clone()) {
        println!("dernier refus            : {e}");
    }
    println!("blocs                    : {count} (de {start_height} à {end_height})");
    println!("incluses dans ces blocs  : {included}");
    println!("plus gros bloc           : {max_block} transactions");
    println!(
        "débit inclus             : {:.1} tx/s",
        included as f64 * 1000.0 / span_ms as f64
    );
    Ok(())
}
