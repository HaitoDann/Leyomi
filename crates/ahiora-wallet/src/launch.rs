//! Démarrage du serveur local, commun au binaire `ahiora-wallet` (navigateur)
//! et à l'application de bureau (fenêtre Tauri, dossier `wallet-app`).

use anyhow::Result;
use std::future::Future;
use std::path::PathBuf;

/// Dossier par défaut du portefeuille : `~/.ahiora-wallet`.
pub fn default_dir() -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map_or_else(|| PathBuf::from("."), PathBuf::from);
    home.join(".ahiora-wallet")
}

/// Ouvre le serveur sur `127.0.0.1:port` (0 : port libre) et renvoie
/// l'adresse de la page avec le serveur à faire tourner.
pub async fn bind(
    dir: PathBuf,
    port: u16,
) -> Result<(String, impl Future<Output = std::io::Result<()>>)> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let port = listener.local_addr()?.port();
    let app = crate::app::router(dir, crate::app::new_token());
    let url = format!("http://127.0.0.1:{port}/");
    Ok((url, async move { axum::serve(listener, app).await }))
}
