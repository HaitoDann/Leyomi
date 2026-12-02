//! API HTTP (JSON) du nœud, et page d'exploration.
//!
//! Lecture : état du réseau, comptes, blocs, validateurs, travail de frappe.
//! Écriture : soumission de transactions et de parts de frappe (encodées en
//! borsh, en hexadécimal).
//!
//! Les montants sont des chaînes (en unités) : un entier de plus de 2⁵³ perd
//! sa précision en JavaScript.

use crate::network::NetMessage;
use crate::node::{SharedRef, lock};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use leyomi_core::{
    Address, MAX_SUPPLY, MELT_PERCENT, MINT_PHASE_MS, MINT_PHASE_TOTAL, MintShare,
    SignedTransaction, decode,
};
use leyomi_keystore::encoding::{hash_to_hex, key_to_hex};
use leyomi_state::ValidatorStatus;
use leyomi_state::staking::{
    MIN_READY_CANDIDATES, MIN_VALIDATOR_STAKE, TRANSITION_STEPS, Transition,
};
use serde::Deserialize;
use serde_json::{Value, json};

const EXPLORER: &str = include_str!("explorer.html");

pub fn router(shared: SharedRef) -> Router {
    Router::new()
        .route("/", get(|| async { Html(EXPLORER) }))
        .route("/explorer", get(|| async { Html(EXPLORER) }))
        .route("/status", get(status))
        .route("/accounts/{address}", get(account))
        .route("/accounts/{address}/history", get(history))
        .route("/blocks/recent", get(recent_blocks))
        .route("/blocks/{height}", get(block))
        .route("/validators", get(validators))
        .route("/mint/work", get(mint_work))
        .route("/transactions", post(submit_tx))
        .route("/shares", post(submit_shares))
        .with_state(shared)
}

fn error(code: StatusCode, message: impl Into<String>) -> Response {
    (code, Json(json!({ "error": message.into() }))).into_response()
}

async fn status(State(shared): State<SharedRef>) -> Json<Value> {
    let s = lock(&shared);
    let st = s.chain.state();
    Json(json!({
        "chain_id": st.chain_id,
        "height": st.height,
        "tip": hash_to_hex(&s.chain.tip_hash()),
        "protocol_version": st.protocol_version,
        "supply": st.supply().to_string(),
        "pending_rewards": st.pending_rewards().to_string(),
        "base_fee_per_byte": st.base_fee_per_byte().to_string(),
        "validators": s.chain.next_validators().len(),
        "peers": s.peers,
        "mempool": s.mempool.len(),
        "pending_shares": s.mempool.shares_len(),
        "mint": {
            "difficulty": st.mint().difficulty,
            "pot": st.mint().pot().to_string(),
            "period_shares": st.mint().period_total(),
        },
        "bascule": bascule_json(st),
        "economy": {
            "max_supply": MAX_SUPPLY.to_string(),
            "reservoir": MAX_SUPPLY.saturating_sub(st.supply()).to_string(),
            "mint_phase_total": MINT_PHASE_TOTAL.to_string(),
            "mint_phase_ms": MINT_PHASE_MS,
            "mint_elapsed_ms": st.mint_elapsed_ms(),
            "mint_pot": st.mint().pot().to_string(),
            "melt_percent": MELT_PERCENT,
        },
        "node": {
            "version": env!("CARGO_PKG_VERSION"),
            "uptime_ms": crate::node::now_ms().saturating_sub(s.started_ms),
        },
        "pending_upgrade": st.pending_upgrade().map(|(v, at)| json!({
            "version": v,
            "active_from_ms": at,
        })),
        "blocks_since_start": s.blocks,
        "blocks_first_round": s.blocks_first_round,
    }))
}

/// Avancement de la bascule vers la preuve d'enjeu (ADR 0009).
fn bascule_json(st: &leyomi_state::State) -> Value {
    let (state, step) = match st.staking().transition() {
        Transition::Waiting => ("en attente", 0),
        Transition::Step(k) => ("transition", k),
        Transition::Done => ("terminée", TRANSITION_STEPS),
    };
    let ready = st
        .staking()
        .records()
        .filter(|(_, v)| {
            !v.bootstrap
                && v.status == ValidatorStatus::Candidate
                && v.self_stake >= MIN_VALIDATOR_STAKE
                && v.presence_ready()
        })
        .count();
    let phase_end = st.phase_end();
    json!({
        "state": state,
        "step": step,
        "steps": TRANSITION_STEPS,
        "mint_phase_over": phase_end != u64::MAX && st.height >= phase_end,
        "phase_end": (phase_end != u64::MAX).then_some(phase_end),
        "ready_candidates": ready,
        "required_candidates": MIN_READY_CANDIDATES,
        "epoch_blocks": st.epoch_blocks(),
    })
}

#[derive(serde::Deserialize)]
struct HistoryQuery {
    /// Lignes de hauteur strictement inférieure (pagination).
    before: Option<u64>,
    limit: Option<usize>,
}

/// Historique d'une adresse tenu par ce nœud (hors protocole), du plus
/// récent au plus ancien. `delta` est l'effet signé sur le solde, en unités.
async fn history(
    State(shared): State<SharedRef>,
    Path(address): Path<String>,
    Query(q): Query<HistoryQuery>,
) -> Response {
    let Ok(addr) = address.parse::<Address>() else {
        return error(StatusCode::BAD_REQUEST, "adresse invalide");
    };
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let s = lock(&shared);
    let lines = match s
        .chain
        .store()
        .history(&addr, q.before.unwrap_or(u64::MAX), limit)
    {
        Ok(l) => l,
        Err(_) => return error(StatusCode::INTERNAL_SERVER_ERROR, "historique illisible"),
    };
    let list: Vec<Value> = lines
        .iter()
        .map(|l| {
            json!({
                "height": l.height,
                "time_ms": l.time_ms,
                "kind": l.kind.as_str(),
                "amount": l.amount.to_string(),
                "fee": l.fee.to_string(),
                "delta": l.delta().to_string(),
                "counterparty": l.counterparty.map(|a| a.to_string()),
                "memo": l.memo.as_ref().map(|m| String::from_utf8_lossy(m).into_owned()),
                "txid": l.txid.map(|h| hash_to_hex(&h)),
            })
        })
        .collect();
    Json(json!({ "address": addr.to_string(), "history": list })).into_response()
}

async fn account(State(shared): State<SharedRef>, Path(address): Path<String>) -> Response {
    let Ok(addr) = address.parse::<Address>() else {
        return error(StatusCode::BAD_REQUEST, "adresse invalide");
    };
    let s = lock(&shared);
    let st = s.chain.state();
    let account = st.account(&addr);
    Json(json!({
        "address": addr.to_string(),
        "balance": account.map_or(0, |a| a.balance).to_string(),
        "nonce": account.map_or(0, |a| a.nonce),
        "key_known": account.is_some_and(|a| a.key.is_some()),
        "multisig": account.and_then(|a| a.multisig.as_ref()).map(|m| json!({
            "threshold": m.threshold,
            "signers": m.signers.iter().map(key_to_hex).collect::<Vec<_>>(),
        })),
    }))
    .into_response()
}

#[derive(serde::Deserialize)]
struct RecentQuery {
    count: Option<u64>,
}

/// Résumé des derniers blocs, du plus récent au plus ancien (au plus 200).
async fn recent_blocks(State(shared): State<SharedRef>, Query(q): Query<RecentQuery>) -> Response {
    let s = lock(&shared);
    let st = s.chain.state();
    let top = s.chain.height();
    let count = q.count.unwrap_or(50).clamp(1, 200);
    let mut list = Vec::new();
    let mut h = top;
    while h >= 1 && u64::try_from(list.len()).unwrap_or(u64::MAX) < count {
        let Ok(Some(block)) = s.chain.store().block(h) else {
            break;
        };
        let commit = s.chain.store().commit(h).ok().flatten();
        let hd = &block.header;
        let proposer = st
            .staking()
            .set_at(h)
            .key(hd.proposer)
            .and_then(|k| st.staking().operator_of(k))
            .and_then(|o| st.staking().validator(&o))
            .map(|v| v.info.name.clone());
        let fees: u64 = block
            .txs
            .iter()
            .fold(0u64, |a, t| a.saturating_add(t.tx.fee));
        list.push(json!({
            "height": hd.height,
            "hash": hash_to_hex(&block.hash()),
            "timestamp_ms": hd.timestamp,
            "round": commit.as_ref().map(|c| c.round),
            "signatures": commit.as_ref().map(|c| c.signatures.len()),
            "transactions": block.txs.len(),
            "fees": fees.to_string(),
            "mint_shares": block.mint_shares.len(),
            "presence": block.presence.len(),
            "bytes": block.encoded_len(),
            "proposer": proposer,
        }));
        h = h.saturating_sub(1);
    }
    Json(json!({ "blocks": list })).into_response()
}

async fn block(State(shared): State<SharedRef>, Path(height): Path<String>) -> Response {
    let s = lock(&shared);
    let h = if height == "latest" {
        s.chain.height()
    } else {
        match height.parse::<u64>() {
            Ok(h) => h,
            Err(_) => return error(StatusCode::BAD_REQUEST, "hauteur invalide"),
        }
    };
    let block = match s.chain.store().block(h) {
        Ok(Some(b)) => b,
        Ok(None) => return error(StatusCode::NOT_FOUND, "bloc inconnu"),
        Err(e) => return error(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    let commit = s.chain.store().commit(h).ok().flatten();
    let hd = &block.header;
    Json(json!({
        "height": hd.height,
        "hash": hash_to_hex(&block.hash()),
        "prev_hash": hash_to_hex(&hd.prev_hash),
        "timestamp_ms": hd.timestamp,
        "proposer": hd.proposer,
        "state_root": hash_to_hex(&hd.state_root),
        "round": commit.as_ref().map(|c| c.round),
        "signatures": commit.as_ref().map(|c| c.signatures.len()),
        "transactions": block.txs.iter().map(|t| json!({
            "id": hash_to_hex(&t.id()),
            "sender": t.tx.sender.to_string(),
            "nonce": t.tx.nonce,
            "fee": t.tx.fee.to_string(),
        })).collect::<Vec<_>>(),
        "mint_shares": block.mint_shares.len(),
    }))
    .into_response()
}

async fn validators(State(shared): State<SharedRef>) -> Json<Value> {
    let s = lock(&shared);
    let st = s.chain.state();
    let active = s.chain.next_validators();
    let total = active.total_power();
    let list: Vec<Value> = active
        .members
        .iter()
        .filter_map(|(key, power)| {
            let op = st.staking().operator_of(key)?;
            let v = st.staking().validator(&op)?;
            let status = match v.status {
                ValidatorStatus::Candidate => "actif",
                ValidatorStatus::Jailed { .. } => "mis à l'écart",
                ValidatorStatus::Left => "parti",
                ValidatorStatus::Banned => "exclu",
            };
            Some(json!({
                "operator": op.to_string(),
                "key": key_to_hex(key),
                "name": v.info.name,
                "site": v.info.site,
                "status": status,
                "bootstrap": v.bootstrap,
                "self_stake": v.self_stake.to_string(),
                "delegated": v.delegated.to_string(),
                "commission_bps": v.commission_bps,
                "max_commission_bps": v.max_commission_bps,
                "epoch_signed": v.epoch_signed,
                "epoch_expected": v.epoch_expected,
                "voting_power": power,
                "voting_power_bps": u128::from(*power)
                    .saturating_mul(10_000)
                    .checked_div(total)
                    .unwrap_or(0),
            }))
        })
        .collect();
    // Candidats hors amorçage, actifs ou non : stake et présence (ADR 0009).
    let candidates: Vec<Value> = st
        .staking()
        .records()
        .filter(|(_, v)| !v.bootstrap && v.status == ValidatorStatus::Candidate)
        .map(|(op, v)| {
            let (signed, expected) = v
                .presence_history
                .iter()
                .fold((0u64, 0u64), |(s, e), (a, b)| {
                    (s.saturating_add(*a), e.saturating_add(*b))
                });
            json!({
                "operator": op.to_string(),
                "name": v.info.name,
                "self_stake": v.self_stake.to_string(),
                "delegated": v.delegated.to_string(),
                "presence_signed": signed,
                "presence_expected": expected,
                "presence_epochs": v.presence_history.len(),
                "presence_current": [v.presence_signed, v.presence_expected],
                "ready": v.presence_ready() && v.self_stake >= MIN_VALIDATOR_STAKE,
            })
        })
        .collect();
    Json(json!({ "active": list, "candidates": candidates }))
}

/// Ce dont un mineur a besoin pour calculer une part valide pour le prochain bloc.
async fn mint_work(State(shared): State<SharedRef>) -> Response {
    let s = lock(&shared);
    let st = s.chain.state();
    let next = st.height.saturating_add(1);
    let Some(seed) = crate::mempool::seed_for(st, next, &s.chain.tip_hash()) else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "clé RandomX pas encore connue",
        );
    };
    Json(json!({
        "chain_id": st.chain_id,
        "next_height": next,
        "anchor_height": st.height,
        "anchor_hash": hash_to_hex(&s.chain.tip_hash()),
        "seed": hash_to_hex(&seed),
        "difficulty": st.mint().difficulty,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct Hex {
    hex: String,
}

async fn submit_tx(State(shared): State<SharedRef>, Json(body): Json<Hex>) -> Response {
    let Ok(bytes) = hex_decode(&body.hex) else {
        return error(StatusCode::BAD_REQUEST, "hexadécimal invalide");
    };
    let Ok(tx) = decode::<SignedTransaction>(&bytes) else {
        return error(StatusCode::BAD_REQUEST, "transaction illisible");
    };
    let id = tx.id();
    let mut guard = lock(&shared);
    let s = &mut *guard;
    match s.mempool.add(s.chain.state(), tx.clone()) {
        Ok(()) => {
            s.broadcast(NetMessage::Txs(vec![tx]));
            Json(json!({ "id": hash_to_hex(&id) })).into_response()
        }
        Err(e) => error(StatusCode::UNPROCESSABLE_ENTITY, e.to_string()),
    }
}

async fn submit_shares(State(shared): State<SharedRef>, Json(body): Json<Hex>) -> Response {
    let Ok(bytes) = hex_decode(&body.hex) else {
        return error(StatusCode::BAD_REQUEST, "hexadécimal invalide");
    };
    let Ok(shares) = decode::<Vec<MintShare>>(&bytes) else {
        return error(StatusCode::BAD_REQUEST, "parts illisibles");
    };
    let mut guard = lock(&shared);
    let s = &mut *guard;
    let tip = s.chain.tip_hash();
    let mut accepted = Vec::new();
    let mut rejected = Vec::new();
    for share in shares {
        match s
            .mempool
            .add_share(s.chain.state(), &tip, share.clone(), s.chain.pow())
        {
            Ok(()) => accepted.push(share),
            Err(e) => rejected.push(e.to_string()),
        }
    }
    let n = accepted.len();
    if n > 0 {
        s.broadcast(NetMessage::Shares(accepted));
    }
    Json(json!({ "accepted": n, "rejected": rejected })).into_response()
}

fn hex_decode(s: &str) -> Result<Vec<u8>, ()> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return Err(());
    }
    (0..s.len())
        .step_by(2)
        .map(|i| {
            s.get(i..i.saturating_add(2))
                .and_then(|b| u8::from_str_radix(b, 16).ok())
                .ok_or(())
        })
        .collect()
}
