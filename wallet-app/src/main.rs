//! Portefeuille Leyomi, application de bureau.
//!
//! Lance le serveur local de `leyomi-wallet` (127.0.0.1, port libre, jeton
//! aléatoire) dans ce processus et l'affiche dans une fenêtre. La fenêtre ne
//! peut naviguer que sur cette adresse ; un lien externe s'ouvre dans le
//! navigateur du système. Aucune commande Tauri n'est exposée à la page.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use anyhow::{Result, anyhow};
use tauri::{WebviewUrl, WebviewWindowBuilder};

fn open_in_system_browser(url: &str) {
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

fn main() -> Result<()> {
    let dir = leyomi_wallet::launch::default_dir();
    let runtime = tokio::runtime::Runtime::new()?;
    let (url, server) = runtime.block_on(leyomi_wallet::launch::bind(dir, 0))?;
    runtime.spawn(server);

    let start: url::Url = url.parse()?;
    let origin = start.origin();
    tauri::Builder::default()
        .setup(move |app| {
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(start.clone()))
                .title("Leyomi")
                .inner_size(1200.0, 820.0)
                .min_inner_size(420.0, 600.0)
                .on_navigation(move |target| {
                    if target.origin() == origin {
                        return true;
                    }
                    if matches!(target.scheme(), "http" | "https") {
                        open_in_system_browser(target.as_str());
                    }
                    false
                })
                .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .map_err(|e| anyhow!("fenêtre : {e}"))?;
    drop(runtime);
    Ok(())
}
