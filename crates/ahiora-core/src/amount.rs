//! Unités monétaires et constantes d'émission (SPEC §3, §5, §6).

/// Montant en unités : 1 pièce = 10⁹ unités.
pub type Amount = u64;

/// Nombre d'unités dans une pièce (9 décimales).
pub const UNITS_PER_COIN: Amount = 1_000_000_000;

/// Plafond absolu : 10⁹ pièces, soit 10¹⁸ unités.
pub const MAX_SUPPLY: Amount = 1_000_000_000 * UNITS_PER_COIN;

/// Durée visée d'un bloc, en millisecondes (SPEC §4).
///
/// L'émission est comptée en temps (ADR 0003) : changer la durée d'un bloc
/// ne change pas le calendrier d'émission.
pub const TARGET_BLOCK_MS: u64 = 12_000;

/// Un jour, en millisecondes.
pub const MS_PER_DAY: u64 = 86_400_000;

/// Une année moyenne (365,25 jours), en millisecondes.
pub const MS_PER_YEAR: u64 = 31_557_600_000;

/// Durée de la phase de frappe : 365 jours de fonctionnement.
pub const MINT_PHASE_MS: u64 = 365 * MS_PER_DAY;

/// Quantité frappée au plus pendant la phase 1 : 150 000 000 pièces.
pub const MINT_PHASE_TOTAL: Amount = 150_000_000 * UNITS_PER_COIN;

/// Écart de temps maximal compté pour un bloc. Au-delà (chaîne arrêtée),
/// le temps n'est pas compté : rien n'est émis pour une panne.
pub const MAX_ISSUANCE_GAP_MS: u64 = 60_000;

/// Durée de vie moyenne du réservoir pour la forge : 18 262 jours (50 ans).
pub const FORGE_LIFETIME_MS: u64 = 18_262 * MS_PER_DAY;

/// Plafond de la forge : 8 % de l'offre par an.
pub const FORGE_MAX_RATE_PERCENT: u64 = 8;

/// Réserve minimale d'un compte : 0,01 pièce (SPEC §3).
pub const MIN_RESERVE: Amount = UNITS_PER_COIN / 100;

/// Plancher du frais de base, par octet de transaction : un envoi simple
/// (environ 200 octets) coûte alors environ 0,0001 pièce (SPEC §7).
pub const MIN_BASE_FEE_PER_BYTE: Amount = 500;

/// Part des frais fondue, en pourcentage ; le reste va au proposeur (SPEC §7).
pub const MELT_PERCENT: Amount = 80;

// Vérifications à la compilation.
const _: () = assert!(MAX_SUPPLY < u64::MAX / 18);
const _: () = assert!(MINT_PHASE_TOTAL < MAX_SUPPLY);

fn mul_div(a: u64, b: u64, c: u64) -> Amount {
    let v = u128::from(a)
        .saturating_mul(u128::from(b))
        .checked_div(u128::from(c))
        .unwrap_or(0);
    Amount::try_from(v).unwrap_or(Amount::MAX)
}

/// Frappe cumulée après `elapsed_ms` de phase 1 : linéaire, plafonnée à
/// [`MINT_PHASE_TOTAL`].
pub fn mint_schedule(elapsed_ms: u64) -> Amount {
    mul_div(
        MINT_PHASE_TOTAL,
        elapsed_ms.min(MINT_PHASE_MS),
        MINT_PHASE_MS,
    )
}

/// Frappe d'un bloc qui compte `delta_ms` après `elapsed_ms` de phase 1.
/// Calculée par différence du cumul : les arrondis ne s'accumulent pas.
pub fn mint_amount(elapsed_ms: u64, delta_ms: u64) -> Amount {
    mint_schedule(elapsed_ms.saturating_add(delta_ms)).saturating_sub(mint_schedule(elapsed_ms))
}

/// Forge d'un bloc qui compte `delta_ms`, `in_circulation` étant l'offre
/// avant le bloc :
///
/// `min(réservoir × Δt / 50 ans, offre × 8 % × Δt / 1 an)`.
///
/// Toujours au plus le réservoir : le plafond ne peut pas être dépassé.
pub fn forge_amount(in_circulation: Amount, delta_ms: u64) -> Amount {
    let room = MAX_SUPPLY.saturating_sub(in_circulation);
    let from_reservoir = mul_div(room, delta_ms, FORGE_LIFETIME_MS);
    let cap = mul_div(
        in_circulation.min(MAX_SUPPLY),
        delta_ms.saturating_mul(FORGE_MAX_RATE_PERCENT),
        MS_PER_YEAR.saturating_mul(100),
    );
    from_reservoir.min(cap).min(room)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supply_is_ten_to_the_eighteen() {
        assert_eq!(MAX_SUPPLY, 10u64.pow(18));
    }

    #[test]
    fn mint_schedule_is_linear_and_capped() {
        assert_eq!(mint_schedule(0), 0);
        assert_eq!(mint_schedule(MINT_PHASE_MS), MINT_PHASE_TOTAL);
        assert_eq!(mint_schedule(MINT_PHASE_MS * 2), MINT_PHASE_TOTAL);
        assert_eq!(mint_schedule(MINT_PHASE_MS / 2), MINT_PHASE_TOTAL / 2);
        // Environ 410 959 pièces par jour.
        assert_eq!(mint_schedule(MS_PER_DAY) / UNITS_PER_COIN, 410_958);
    }

    #[test]
    fn mint_by_blocks_sums_exactly() {
        let mut elapsed = 0;
        let mut total = 0;
        // Blocs de 7 s, puis 12 s : le total ne dépend pas de la durée d'un bloc.
        while elapsed < MINT_PHASE_MS {
            let d = if elapsed < MINT_PHASE_MS / 2 {
                7_000
            } else {
                12_000
            };
            total += mint_amount(elapsed, d);
            elapsed += d;
        }
        assert_eq!(total, MINT_PHASE_TOTAL);
        assert_eq!(mint_amount(MINT_PHASE_MS, 12_000), 0);
    }

    #[test]
    fn forge_starts_at_eight_percent() {
        // 150 M en circulation : le plafond de 8 % s'applique.
        let supply = MINT_PHASE_TOTAL;
        let day = forge_amount(supply, MS_PER_DAY);
        let expected = (u128::from(supply) * 8 * u128::from(MS_PER_DAY)
            / (100 * u128::from(MS_PER_YEAR))) as u64;
        assert!(day.abs_diff(expected) <= 1);
        // 600 M : la part du réservoir est plus petite que le plafond.
        let supply = 600_000_000 * UNITS_PER_COIN;
        assert_eq!(
            forge_amount(supply, MS_PER_DAY),
            (MAX_SUPPLY - supply) / 18_262
        );
    }

    #[test]
    fn forge_never_exceeds_cap() {
        assert_eq!(forge_amount(MAX_SUPPLY, MS_PER_DAY), 0);
        assert_eq!(forge_amount(MAX_SUPPLY + 5, MS_PER_DAY), 0);
        assert_eq!(forge_amount(0, MS_PER_DAY), 0);
        let mut supply = MAX_SUPPLY - 1_000;
        for _ in 0..10 {
            supply += forge_amount(supply, u64::MAX);
            assert!(supply <= MAX_SUPPLY);
        }
    }

    #[test]
    fn forge_curve_matches_adr() {
        // Simulation journalière sans melt : environ 4,8 % d'inflation à 10 ans.
        let mut supply = MINT_PHASE_TOTAL;
        for _ in 0..3_652 {
            supply += forge_amount(supply, MS_PER_DAY);
        }
        let year = forge_amount(supply, MS_PER_YEAR);
        let rate = year as f64 / supply as f64;
        assert!((0.045..0.052).contains(&rate), "{rate}");
    }
}
