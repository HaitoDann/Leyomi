//! Client de l'API d'un nœud : HTTP/1.1 minimal pour `hôte:port` (nœud local
//! ou tunnel), HTTPS par `ureq` (TLS rustls, certificats Mozilla) pour une
//! adresse `https://…` (nœud public).

use ahiora_core::{Hash, MintShare, SignedTransaction, encode};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Node {
    pub addr: String,
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Empreinte hexadécimale de 32 octets.
pub fn hash_from_hex(s: &str) -> Result<Hash> {
    let bytes = hex::decode(s.trim()).context("empreinte : hexadécimal invalide")?;
    bytes
        .try_into()
        .map_err(|_| anyhow!("une empreinte fait 32 octets"))
}

/// Corps JSON d'une réponse, ou l'erreur annoncée par le nœud.
fn finish(ok: bool, body: &str) -> Result<Value> {
    let json: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    if !ok {
        bail!(
            "{}",
            json.get("error")
                .and_then(Value::as_str)
                .unwrap_or("refusé par le nœud")
        );
    }
    Ok(json)
}

impl Node {
    pub fn new(addr: impl Into<String>) -> Self {
        Self { addr: addr.into() }
    }

    fn socket(&self) -> Result<SocketAddr> {
        self.addr
            .to_socket_addrs()
            .with_context(|| format!("adresse du nœud invalide : {}", self.addr))?
            .next()
            .ok_or_else(|| anyhow!("adresse du nœud introuvable : {}", self.addr))
    }

    /// Requête vers l'API ; renvoie le corps JSON, ou l'erreur du nœud.
    pub fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        if self.addr.starts_with("https://") {
            return self.call_https(method, path, body);
        }
        let addr = self.socket()?;
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
            .with_context(|| format!("nœud injoignable ({})", self.addr))?;
        stream.set_read_timeout(Some(Duration::from_secs(30)))?;
        let payload = body.map(Value::to_string).unwrap_or_default();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            self.addr,
            payload.len()
        );
        stream.write_all(request.as_bytes())?;
        let mut response = String::new();
        stream.read_to_string(&mut response)?;
        let (head, body) = response
            .split_once("\r\n\r\n")
            .ok_or_else(|| anyhow!("réponse invalide du nœud"))?;
        let ok = head
            .lines()
            .next()
            .is_some_and(|l| l.split_whitespace().nth(1) == Some("200"));
        finish(ok, body)
    }

    fn call_https(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .build()
            .into();
        let url = format!("{}{path}", self.addr.trim_end_matches('/'));
        let response = match (method, body) {
            ("GET", _) => agent.get(&url).call(),
            (_, payload) => agent
                .post(&url)
                .header("content-type", "application/json")
                .send(payload.map(Value::to_string).unwrap_or_default()),
        };
        let mut response = response.with_context(|| format!("nœud injoignable ({})", self.addr))?;
        let ok = response.status().as_u16() == 200;
        let text = response
            .body_mut()
            .read_to_string()
            .context("réponse invalide du nœud")?;
        finish(ok, &text)
    }

    pub fn status(&self) -> Result<Value> {
        self.call("GET", "/status", None)
    }

    pub fn account(&self, address: &str) -> Result<Value> {
        self.call("GET", &format!("/accounts/{address}"), None)
    }

    /// Historique d'une adresse tenu par le nœud, du plus récent au plus ancien.
    pub fn history(&self, address: &str, limit: usize) -> Result<Value> {
        self.call(
            "GET",
            &format!("/accounts/{address}/history?limit={limit}"),
            None,
        )
    }

    /// État d'une transaction : `pending`, `confirmed` (avec `height`) ou
    /// `unknown`.
    pub fn tx_status(&self, id: &str) -> Result<Value> {
        if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("identifiant invalide");
        }
        self.call("GET", &format!("/transactions/{id}"), None)
    }

    pub fn validators(&self) -> Result<Value> {
        self.call("GET", "/validators", None)
    }

    pub fn mint_work(&self) -> Result<Value> {
        self.call("GET", "/mint/work", None)
    }

    pub fn submit_tx(&self, tx: &SignedTransaction) -> Result<String> {
        let r = self.call(
            "POST",
            "/transactions",
            Some(&serde_json::json!({ "hex": to_hex(&encode(tx)) })),
        )?;
        Ok(r.get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned())
    }

    /// Renvoie le nombre de parts acceptées.
    /// Soumet des parts : nombre d'acceptées, et raison de chaque refus.
    pub fn submit_shares(&self, shares: &[MintShare]) -> Result<(u64, Vec<String>)> {
        let r = self.call(
            "POST",
            "/shares",
            Some(&serde_json::json!({ "hex": to_hex(&encode(&shares.to_vec())) })),
        )?;
        let accepted = r.get("accepted").and_then(Value::as_u64).unwrap_or(0);
        let rejected = r
            .get("rejected")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        Ok((accepted, rejected))
    }
}
