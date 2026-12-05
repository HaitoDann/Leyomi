//! `leyomi-wallet` : lance le portefeuille et l'ouvre dans le navigateur.

use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "leyomi-wallet", version, about = "Portefeuille Leyomi")]
struct Cli {
    /// Dossier du portefeuille (par défaut : ~/.leyomi-wallet).
    #[arg(long)]
    dir: Option<PathBuf>,
    /// Port local (0 : choisi automatiquement).
    #[arg(long, default_value_t = 0)]
    port: u16,
    /// Ne pas ouvrir le navigateur.
    #[arg(long)]
    no_browser: bool,
}

fn open_browser(url: &str) {
    #[cfg(target_os = "windows")]
    let result = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
    #[cfg(target_os = "macos")]
    let result = std::process::Command::new("open").arg(url).spawn();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let result = std::process::Command::new("xdg-open").arg(url).spawn();
    if result.is_err() {
        println!("Ouvrez cette adresse dans votre navigateur : {url}");
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let dir = cli.dir.unwrap_or_else(leyomi_wallet::launch::default_dir);
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async move {
        let (url, server) = leyomi_wallet::launch::bind(dir.clone(), cli.port).await?;
        println!("Portefeuille Leyomi : {url}");
        println!("Dossier : {}", dir.display());
        println!("Fermez cette fenêtre pour quitter.");
        if !cli.no_browser {
            open_browser(&url);
        }
        server.await?;
        anyhow::Ok(())
    })
}
