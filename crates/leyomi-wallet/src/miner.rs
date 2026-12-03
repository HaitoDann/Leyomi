//! Mineur intégré : frappe RandomX sur plusieurs cœurs.
//!
//! Un fil rafraîchit le travail (`/mint/work`) toutes les 2 s ; chaque fil de
//! calcul a sa propre machine RandomX et essaie des nonces distincts ; les
//! parts trouvées sont envoyées par lots.

use crate::node::{Node, hash_from_hex};
use leyomi_core::{Address, Hash, MintShare};
use leyomi_pow::RandomXHasher;
use leyomi_state::{PowHasher, meets_target};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
struct Work {
    chain_id: String,
    anchor_height: u64,
    anchor_hash: Hash,
    seed: Hash,
    difficulty: u64,
}

#[derive(Default)]
struct Counters {
    hashes: AtomicU64,
    found: AtomicU64,
    accepted: AtomicU64,
    /// Refusées par le nœud (raison dans `last_rejection`).
    rejected: AtomicU64,
    /// Écartées avant l'envoi : au-delà de 100 par envoi (un bloc n'en prend
    /// pas plus, et le nœud vérifie chacune avec RandomX). Arrive quand la
    /// difficulté est trop basse pour la puissance de calcul. Sur un réseau
    /// de test à blocs rapides, elle peut rester au minimum : les parts
    /// vérifiées n'atteignent pas la cible de 2 000 par période qui la ferait
    /// monter (lancer alors `devnet --mint-difficulty` plus haut).
    dropped: AtomicU64,
}

/// État affiché par la page.
#[derive(Clone, Debug, Serialize)]
pub struct MinerStatus {
    pub running: bool,
    pub threads: usize,
    pub beneficiary: Option<String>,
    pub hashes_per_second: f64,
    pub found: u64,
    pub accepted: u64,
    pub rejected: u64,
    pub dropped: u64,
    /// Raison du dernier refus du nœud.
    pub last_rejection: Option<String>,
    pub difficulty: Option<u64>,
    pub last_error: Option<String>,
}

pub struct Miner {
    stop: Arc<AtomicBool>,
    counters: Arc<Counters>,
    work: Arc<Mutex<Option<Work>>>,
    last_error: Arc<Mutex<Option<String>>>,
    last_rejection: Arc<Mutex<Option<String>>>,
    handles: Vec<JoinHandle<()>>,
    threads: usize,
    beneficiary: Option<Address>,
    started: Option<Instant>,
}

impl Default for Miner {
    fn default() -> Self {
        Self {
            stop: Arc::new(AtomicBool::new(true)),
            counters: Arc::new(Counters::default()),
            work: Arc::new(Mutex::new(None)),
            last_error: Arc::new(Mutex::new(None)),
            last_rejection: Arc::new(Mutex::new(None)),
            handles: Vec::new(),
            threads: 0,
            beneficiary: None,
            started: None,
        }
    }
}

fn parse_work(v: &serde_json::Value) -> Option<Work> {
    Some(Work {
        chain_id: v.get("chain_id")?.as_str()?.to_owned(),
        anchor_height: v.get("anchor_height")?.as_u64()?,
        anchor_hash: hash_from_hex(v.get("anchor_hash")?.as_str()?).ok()?,
        seed: hash_from_hex(v.get("seed")?.as_str()?).ok()?,
        difficulty: v.get("difficulty")?.as_u64()?,
    })
}

impl Miner {
    pub fn is_running(&self) -> bool {
        !self.stop.load(Ordering::Relaxed)
    }

    pub fn start(&mut self, node: Node, beneficiary: Address, threads: usize) {
        self.stop_and_wait();
        let threads = threads.clamp(1, 64);
        self.stop = Arc::new(AtomicBool::new(false));
        self.counters = Arc::new(Counters::default());
        self.work = Arc::new(Mutex::new(None));
        self.threads = threads;
        self.beneficiary = Some(beneficiary);
        self.started = Some(Instant::now());
        // Parts trouvées, avec leur empreinte RandomX pour les revérifier si
        // la difficulté monte avant l'envoi.
        let found: Arc<Mutex<Vec<(MintShare, leyomi_core::Hash)>>> =
            Arc::new(Mutex::new(Vec::new()));

        // Travail et envoi des parts.
        {
            let (stop, work, found, counters, err, rejection, node) = (
                self.stop.clone(),
                self.work.clone(),
                found.clone(),
                self.counters.clone(),
                self.last_error.clone(),
                self.last_rejection.clone(),
                node,
            );
            self.handles.push(std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    match node.mint_work() {
                        Ok(v) => {
                            if let (Some(w), Ok(mut slot)) = (parse_work(&v), work.lock()) {
                                *slot = Some(w);
                            }
                            if let Ok(mut e) = err.lock() {
                                *e = None;
                            }
                        }
                        Err(e) => {
                            if let Ok(mut slot) = err.lock() {
                                *slot = Some(format!("{e:#}"));
                            }
                        }
                    }
                    let pending: Vec<(MintShare, leyomi_core::Hash)> = found
                        .lock()
                        .map(|mut f| std::mem::take(&mut *f))
                        .unwrap_or_default();
                    // La difficulté a pu monter depuis le calcul : une part qui
                    // n'atteint plus la cible serait refusée, on l'écarte ici.
                    let current = work
                        .lock()
                        .ok()
                        .and_then(|g| g.as_ref().map(|w| w.difficulty));
                    let (batch, stale): (Vec<_>, Vec<_>) = pending
                        .into_iter()
                        .partition(|(_, h)| current.is_none_or(|d| meets_target(h, d)));
                    if !stale.is_empty() {
                        let n = u64::try_from(stale.len()).unwrap_or(0);
                        counters.dropped.fetch_add(n, Ordering::Relaxed);
                    }
                    let batch: Vec<MintShare> = batch.into_iter().map(|(s, _)| s).collect();
                    if !batch.is_empty() {
                        if let Ok((n, refused)) = node.submit_shares(&batch) {
                            counters.accepted.fetch_add(n, Ordering::Relaxed);
                            let count = u64::try_from(refused.len()).unwrap_or(0);
                            counters.rejected.fetch_add(count, Ordering::Relaxed);
                            if let (Some(last), Ok(mut slot)) = (refused.last(), rejection.lock()) {
                                *slot = Some(last.clone());
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
            }));
        }

        // Fils de calcul.
        for t in 0..threads {
            let (stop, work, found, counters) = (
                self.stop.clone(),
                self.work.clone(),
                found.clone(),
                self.counters.clone(),
            );
            let start_nonce = u64::try_from(t).unwrap_or(0) << 48;
            self.handles.push(std::thread::spawn(move || {
                let pow = RandomXHasher::new();
                let mut nonce = start_nonce;
                while !stop.load(Ordering::Relaxed) {
                    let Some(w) = work.lock().ok().and_then(|g| g.clone()) else {
                        std::thread::sleep(Duration::from_millis(200));
                        continue;
                    };
                    let share = MintShare {
                        chain_id: w.chain_id.clone(),
                        beneficiary,
                        anchor_height: w.anchor_height,
                        anchor_hash: w.anchor_hash,
                        nonce,
                    };
                    nonce = nonce.wrapping_add(1);
                    let h = pow.hash(&w.seed, &share.pow_input());
                    counters.hashes.fetch_add(1, Ordering::Relaxed);
                    if meets_target(&h, w.difficulty) {
                        counters.found.fetch_add(1, Ordering::Relaxed);
                        if let Ok(mut f) = found.lock() {
                            // Pas plus de 100 parts par envoi (un bloc n'en prend pas plus).
                            if f.len() < 100 {
                                f.push((share, h));
                            } else {
                                counters.dropped.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                }
            }));
        }
    }

    pub fn stop_and_wait(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
        self.started = None;
    }

    /// Arrête sans attendre la fin des calculs en cours.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.handles.clear();
        self.started = None;
    }

    pub fn status(&self) -> MinerStatus {
        let elapsed = self.started.map_or(0.0, |s| s.elapsed().as_secs_f64());
        let hashes = self.counters.hashes.load(Ordering::Relaxed);
        #[allow(clippy::cast_precision_loss)]
        let rate = if elapsed > 0.0 {
            hashes as f64 / elapsed
        } else {
            0.0
        };
        MinerStatus {
            running: self.is_running(),
            threads: self.threads,
            beneficiary: self.beneficiary.map(|a| a.to_string()),
            hashes_per_second: rate,
            found: self.counters.found.load(Ordering::Relaxed),
            accepted: self.counters.accepted.load(Ordering::Relaxed),
            rejected: self.counters.rejected.load(Ordering::Relaxed),
            dropped: self.counters.dropped.load(Ordering::Relaxed),
            last_rejection: self.last_rejection.lock().ok().and_then(|e| e.clone()),
            difficulty: self
                .work
                .lock()
                .ok()
                .and_then(|w| w.as_ref().map(|w| w.difficulty)),
            last_error: self.last_error.lock().ok().and_then(|e| e.clone()),
        }
    }
}
