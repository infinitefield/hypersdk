//! User balance query commands.
//!
//! This module provides commands for querying user balances on Hyperliquid.

use std::io::{Write, stdout};

use clap::Args;
use hypersdk::{
    Address, hypercore,
    hypercore::types::{ClearinghouseState, UserBalance},
};
use rust_decimal::Decimal;
use serde::Serialize;

use crate::utils::OutputFormat;

/// Serializable balance data for JSON output.
#[derive(Serialize)]
struct BalanceOutput {
    spot: Vec<SpotBalance>,
    perp: AccountState,
    dexes: Vec<DexState>,
}

#[derive(Serialize)]
struct SpotBalance {
    coin: String,
    hold: Decimal,
    total: Decimal,
}

#[derive(Serialize)]
struct AccountState {
    account_value: Decimal,
    margin_used: Decimal,
    withdrawable: Decimal,
    positions: Vec<Position>,
}

#[derive(Serialize)]
struct DexState {
    name: String,
    #[serde(flatten)]
    account: AccountState,
}

#[derive(Serialize)]
struct Position {
    coin: String,
    size: Decimal,
    entry_price: Option<Decimal>,
    unrealized_pnl: Decimal,
}

impl From<&ClearinghouseState> for AccountState {
    fn from(state: &ClearinghouseState) -> Self {
        Self {
            account_value: state.margin_summary.account_value,
            margin_used: state.margin_summary.total_margin_used,
            withdrawable: state.withdrawable,
            positions: state
                .asset_positions
                .iter()
                .map(|p| Position {
                    coin: p.position.coin.clone(),
                    size: p.position.szi,
                    entry_price: p.position.entry_px,
                    unrealized_pnl: p.position.unrealized_pnl,
                })
                .collect(),
        }
    }
}

/// Command to query all balances for a user address.
///
/// Retrieves and displays spot, perp, and all DEX balances for the specified address.
///
/// # Example
///
/// ```bash
/// hypecli balance 0x1234567890abcdef1234567890abcdef12345678
/// hypecli balance 0x1234... --format table
/// hypecli balance 0x1234... --format json
/// ```
#[derive(Args)]
pub struct BalanceCmd {
    /// User address to query balances for.
    pub user: Address,

    /// Output format.
    #[arg(long, default_value = "pretty")]
    pub format: OutputFormat,

    /// Skip querying HIP-3 DEX balances.
    #[arg(long)]
    pub skip_hip3: bool,
}

impl BalanceCmd {
    pub async fn run(self) -> anyhow::Result<()> {
        let core = hypercore::mainnet();

        // Query spot balances
        let spot_balances = core.user_balances(self.user).await?;

        // Query perp clearinghouse state
        let perp_state = core.clearinghouse_state(self.user, None).await?;

        // Query all DEXes (unless --skip-hip3 is set)
        let mut dex_states = Vec::new();
        if !self.skip_hip3 {
            let dexes = core.perp_dexes().await?;
            for dex in &dexes {
                let dex_name = dex.name();
                let state = core
                    .clearinghouse_state(self.user, Some(dex_name.to_string()))
                    .await?;
                dex_states.push((dex_name.to_string(), state));
            }
        }

        match self.format {
            OutputFormat::Pretty => self.print_pretty(&spot_balances, &perp_state, &dex_states)?,
            OutputFormat::Table => self.print_table(&spot_balances, &perp_state, &dex_states)?,
            OutputFormat::Json => self.print_json(&spot_balances, &perp_state, &dex_states)?,
        }

        Ok(())
    }

    fn print_pretty(
        &self,
        spot_balances: &[UserBalance],
        perp_state: &ClearinghouseState,
        dex_states: &[(String, ClearinghouseState)],
    ) -> anyhow::Result<()> {
        // Spot balances
        println!("=== Spot Balances ===");
        if spot_balances.is_empty() {
            println!("(no spot balances)");
        } else {
            for balance in spot_balances {
                println!(
                    "  {}: {} (hold: {})",
                    balance.coin, balance.total, balance.hold
                );
            }
        }
        println!();

        print_account("Perp Account", perp_state);
        for (name, state) in dex_states {
            print_account(&format!("DEX: {}", name), state);
        }

        Ok(())
    }

    fn print_table(
        &self,
        spot_balances: &[UserBalance],
        perp_state: &ClearinghouseState,
        dex_states: &[(String, ClearinghouseState)],
    ) -> anyhow::Result<()> {
        let mut writer = tabwriter::TabWriter::new(stdout());

        // Header
        writeln!(&mut writer, "venue\tcoin\tavailable\thold")?;

        // Spot balances
        for balance in spot_balances {
            let available = balance.total - balance.hold;
            writeln!(
                &mut writer,
                "spot\t{}\t{}\t{}",
                balance.coin, available, balance.hold
            )?;
        }

        // Perp account - available is withdrawable, hold is account_value - withdrawable
        let perp_available = perp_state.withdrawable;
        let perp_hold = perp_state.margin_summary.account_value - perp_state.withdrawable;
        writeln!(&mut writer, "perp\tUSD\t{}\t{}", perp_available, perp_hold)?;

        // DEX states
        for (name, state) in dex_states {
            let dex_available = state.withdrawable;
            let dex_hold = state.margin_summary.account_value - state.withdrawable;
            // Only show if there's any balance
            if state.margin_summary.account_value != Decimal::ZERO {
                writeln!(
                    &mut writer,
                    "{}\tUSD\t{}\t{}",
                    name, dex_available, dex_hold
                )?;
            }
        }

        writer.flush()?;
        Ok(())
    }

    fn print_json(
        &self,
        spot_balances: &[UserBalance],
        perp_state: &ClearinghouseState,
        dex_states: &[(String, ClearinghouseState)],
    ) -> anyhow::Result<()> {
        let output = BalanceOutput {
            spot: spot_balances
                .iter()
                .map(|b| SpotBalance {
                    coin: b.coin.clone(),
                    hold: b.hold,
                    total: b.total,
                })
                .collect(),
            perp: perp_state.into(),
            dexes: dex_states
                .iter()
                .map(|(name, state)| DexState {
                    name: name.clone(),
                    account: state.into(),
                })
                .collect(),
        };

        println!("{}", serde_json::to_string_pretty(&output)?);
        Ok(())
    }
}

/// Prints one perp account block: its margin summary and open positions.
fn print_account(heading: &str, state: &ClearinghouseState) {
    println!("=== {} ===", heading);
    println!("  Account value: {}", state.margin_summary.account_value);
    println!(
        "  Margin used:   {}",
        state.margin_summary.total_margin_used
    );
    println!("  Withdrawable:  {}", state.withdrawable);

    if !state.asset_positions.is_empty() {
        println!("  Positions:");
        for pos in &state.asset_positions {
            let entry_px = pos
                .position
                .entry_px
                .map(|p| p.to_string())
                .unwrap_or_else(|| "-".to_string());
            println!(
                "    {}: {} @ {} (pnl: {})",
                pos.position.coin, pos.position.szi, entry_px, pos.position.unrealized_pnl
            );
        }
    }
    println!();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The JSON shape `DexState` had before it flattened `AccountState`.
    #[derive(Serialize)]
    struct FlatDexState {
        name: String,
        account_value: Decimal,
        margin_used: Decimal,
        withdrawable: Decimal,
        positions: Vec<Position>,
    }

    fn positions() -> Vec<Position> {
        vec![
            Position {
                coin: "xyz:GOLD".into(),
                size: Decimal::new(-15, 1),
                entry_price: Some(Decimal::new(367427, 2)),
                unrealized_pnl: Decimal::new(-66243755, 5),
            },
            Position {
                coin: "xyz:HOOD".into(),
                size: Decimal::new(3, 0),
                entry_price: None,
                unrealized_pnl: Decimal::ZERO,
            },
        ]
    }

    #[test]
    fn dex_state_json_keeps_its_flat_shape() {
        let flattened = vec![DexState {
            name: "xyz".into(),
            account: AccountState {
                account_value: Decimal::new(1234567, 3),
                margin_used: Decimal::new(10, 1),
                withdrawable: Decimal::new(2, 0),
                positions: positions(),
            },
        }];
        let flat = vec![FlatDexState {
            name: "xyz".into(),
            account_value: Decimal::new(1234567, 3),
            margin_used: Decimal::new(10, 1),
            withdrawable: Decimal::new(2, 0),
            positions: positions(),
        }];
        assert_eq!(
            serde_json::to_string_pretty(&flattened).unwrap(),
            serde_json::to_string_pretty(&flat).unwrap()
        );
    }
}
