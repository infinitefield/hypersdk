//! Non-funding ledger updates: deposits, withdrawals, transfers, liquidations and the rest.
//!
//! Returned by the `userNonFundingLedgerUpdates` info request and the websocket subscription
//! of the same name.
//!
//! <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/websocket/subscriptions>

use super::{LeverageType, RawJson, api::BorrowLendOperation, deserialize_tagged_or_unknown};
use alloy::primitives::Address;
use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// One entry of a user's non-funding ledger.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LedgerEntry {
    /// Unix timestamp in milliseconds.
    pub time: u64,
    /// Hash of the transaction that produced the update.
    pub hash: String,
    /// What changed.
    pub delta: LedgerUpdate,
}

/// A change to a user's balances that is not a funding payment.
///
/// A `type` the SDK does not know yet is kept as [`LedgerUpdate::Unknown`], so a new kind of
/// update does not break the feed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(remote = "Self")]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum LedgerUpdate {
    /// USDC deposited from the bridge.
    Deposit { usdc: Decimal },
    /// USDC withdrawn to the bridge.
    Withdraw {
        usdc: Decimal,
        nonce: u64,
        fee: Decimal,
    },
    /// USDC sent between two accounts on the perp side.
    InternalTransfer {
        usdc: Decimal,
        user: Address,
        destination: Address,
        fee: Decimal,
    },
    /// USDC moved between a master account and one of its subaccounts.
    SubAccountTransfer {
        usdc: Decimal,
        user: Address,
        destination: Address,
    },
    /// The account was liquidated.
    Liquidation(LedgerLiquidation),
    /// A vault was created.
    VaultCreate {
        vault: Address,
        usdc: Decimal,
        fee: Decimal,
    },
    /// USDC deposited into a vault.
    VaultDeposit(VaultDelta),
    /// USDC distributed by a vault to its depositors.
    VaultDistribution(VaultDelta),
    /// USDC withdrawn from a vault.
    VaultWithdraw(VaultWithdrawal),
    /// Commission paid to a vault leader.
    VaultLeaderCommission { user: Address, usdc: Decimal },
    /// A spot token sent between two accounts.
    SpotTransfer(SpotTransfer),
    /// USDC moved between the perp and spot balances.
    AccountClassTransfer { usdc: Decimal, to_perp: bool },
    /// Tokens received at a spot token's genesis.
    SpotGenesis { token: String, amount: Decimal },
    /// Rewards claimed.
    RewardsClaim { amount: Decimal, token: String },
    /// A token sent between accounts or dexes with `sendAsset`.
    Send(AssetSend),
    /// Tokens moved into or out of staking.
    CStakingTransfer {
        token: String,
        amount: Decimal,
        is_deposit: bool,
    },
    /// A borrow or lend operation.
    BorrowLend {
        token: String,
        operation: BorrowLendOperation,
        amount: Decimal,
        interest_amount: Decimal,
    },
    /// Funds deposited into a HIP-3 dex's liquidator.
    Hip3LiquidatorDeposit(Hip3LiquidatorTransfer),
    /// Funds withdrawn from a HIP-3 dex's liquidator.
    Hip3LiquidatorWithdraw(Hip3LiquidatorTransfer),
    /// Gas paid to activate the account.
    AccountActivationGas(GasPayment),
    /// Gas paid in a deploy auction.
    DeployGasAuction(GasPayment),
    /// Gas paid in a gossip priority auction.
    GossipPriorityGasAuction(GasPayment),
    /// Extra request weight bought with USDC.
    ReserveRequestWeight { weight: u64, usdc: Decimal },
    /// Fee paid to activate dex abstraction on a HIP-3 dex. Not in the docs.
    ActivateDexAbstraction {
        dex: String,
        token: String,
        amount: Decimal,
    },
    /// An update of a `type` the SDK does not model yet, kept as the raw JSON object.
    #[serde(skip)]
    Unknown(RawJson),
}

impl Serialize for LedgerUpdate {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Unknown(raw) => raw.serialize(serializer),
            known => Self::serialize(known, serializer),
        }
    }
}

impl<'de> Deserialize<'de> for LedgerUpdate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_or_unknown(deserializer, |json| Self::deserialize(json), Self::Unknown)
    }
}

/// The account state at a liquidation, in [`LedgerUpdate::Liquidation`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerLiquidation {
    /// Total notional of the positions liquidated.
    pub liquidated_ntl_pos: Decimal,
    /// Account value at liquidation. For an isolated position, the isolated account value.
    pub account_value: Decimal,
    pub leverage_type: LeverageType,
    pub liquidated_positions: Vec<LiquidatedPosition>,
}

/// A position closed by a liquidation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LiquidatedPosition {
    pub coin: String,
    /// Signed size, negative for a short.
    pub szi: Decimal,
}

/// USDC moving into or out of a vault, in [`LedgerUpdate::VaultDeposit`] and
/// [`LedgerUpdate::VaultDistribution`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultDelta {
    pub vault: Address,
    pub usdc: Decimal,
}

/// A withdrawal from a vault, in [`LedgerUpdate::VaultWithdraw`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultWithdrawal {
    pub vault: Address,
    pub user: Address,
    pub requested_usd: Decimal,
    pub commission: Decimal,
    pub closing_cost: Decimal,
    pub basis: Decimal,
    pub net_withdrawn_usd: Decimal,
}

/// A spot token transfer, in [`LedgerUpdate::SpotTransfer`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotTransfer {
    pub token: String,
    pub amount: Decimal,
    pub usdc_value: Decimal,
    pub user: Address,
    pub destination: Address,
    pub fee: Decimal,
    pub native_token_fee: Decimal,
    pub nonce: Option<u64>,
    pub fee_token: String,
}

/// A `sendAsset` transfer, in [`LedgerUpdate::Send`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetSend {
    pub user: Address,
    pub destination: Address,
    /// Dex the funds left. Empty for the default perp dex, `"spot"` for spot.
    pub source_dex: String,
    /// Dex the funds arrived at. Empty for the default perp dex, `"spot"` for spot.
    pub destination_dex: String,
    pub token: String,
    pub amount: Decimal,
    pub usdc_value: Decimal,
    pub fee: Decimal,
    pub native_token_fee: Decimal,
    pub nonce: u64,
    pub fee_token: String,
}

/// Funds moved for a HIP-3 dex's liquidator.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hip3LiquidatorTransfer {
    pub dex: String,
    pub amount: Decimal,
    pub token: String,
}

/// A gas payment.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GasPayment {
    pub token: String,
    pub amount: Decimal,
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "0x0000000000000000000000000000000000000001";
    const B: &str = "0x0000000000000000000000000000000000000002";

    /// One delta of every modelled `type`, in the wire shape, as compact JSON.
    fn every_delta() -> Vec<String> {
        [
            r#"{"type":"deposit","usdc":"10.0"}"#.to_string(),
            r#"{"type":"withdraw","usdc":"10.0","nonce":7,"fee":"1.0"}"#.to_string(),
            format!(r#"{{"type":"internalTransfer","usdc":"5.0","user":"{A}","destination":"{B}","fee":"0.0"}}"#),
            format!(r#"{{"type":"subAccountTransfer","usdc":"5.0","user":"{A}","destination":"{B}"}}"#),
            r#"{"type":"liquidation","liquidatedNtlPos":"4137.7","accountValue":"85.9","leverageType":"Cross","liquidatedPositions":[{"coin":"BTC","szi":"-0.5"}]}"#.to_string(),
            format!(r#"{{"type":"vaultCreate","vault":"{A}","usdc":"200.0","fee":"0.0"}}"#),
            format!(r#"{{"type":"vaultDeposit","vault":"{A}","usdc":"9000.0"}}"#),
            format!(r#"{{"type":"vaultDistribution","vault":"{A}","usdc":"12.5"}}"#),
            format!(r#"{{"type":"vaultWithdraw","vault":"{A}","user":"{B}","requestedUsd":"25.0","commission":"0.0","closingCost":"-0.000001","basis":"21.0","netWithdrawnUsd":"25.0"}}"#),
            format!(r#"{{"type":"vaultLeaderCommission","user":"{A}","usdc":"3.2"}}"#),
            format!(r#"{{"type":"spotTransfer","token":"USDC","amount":"1338.0","usdcValue":"1338.0","user":"{A}","destination":"{B}","fee":"1.0","nativeTokenFee":"0.0","nonce":null,"feeToken":""}}"#),
            r#"{"type":"accountClassTransfer","usdc":"50.0","toPerp":true}"#.to_string(),
            r#"{"type":"spotGenesis","token":"PURR","amount":"100.0"}"#.to_string(),
            r#"{"type":"rewardsClaim","amount":"20.4","token":"USDC"}"#.to_string(),
            format!(r#"{{"type":"send","user":"{A}","destination":"{B}","sourceDex":"spot","destinationDex":"","token":"USDC","amount":"120.5","usdcValue":"120.5","fee":"0.0","nativeTokenFee":"0.00002","nonce":1773384796479,"feeToken":""}}"#),
            r#"{"type":"cStakingTransfer","token":"HYPE","amount":"3.0","isDeposit":false}"#.to_string(),
            r#"{"type":"borrowLend","token":"HYPE","operation":"supply","amount":"0.5","interestAmount":"0.0"}"#.to_string(),
            r#"{"type":"hip3LiquidatorDeposit","dex":"xyz","amount":"10.0","token":"USDC"}"#.to_string(),
            r#"{"type":"hip3LiquidatorWithdraw","dex":"xyz","amount":"10.0","token":"USDC"}"#.to_string(),
            r#"{"type":"accountActivationGas","token":"USDC","amount":"1.0"}"#.to_string(),
            r#"{"type":"deployGasAuction","token":"HYPE","amount":"500.0"}"#.to_string(),
            r#"{"type":"gossipPriorityGasAuction","token":"HYPE","amount":"0.1"}"#.to_string(),
            r#"{"type":"reserveRequestWeight","weight":1000,"usdc":"0.5"}"#.to_string(),
            r#"{"type":"activateDexAbstraction","dex":"xyz","token":"USDC","amount":"0.007993"}"#.to_string(),
        ]
        .into()
    }

    #[test]
    fn every_delta_parses_and_round_trips() {
        for json in every_delta() {
            let update: LedgerUpdate = serde_json::from_str(&json).unwrap();
            assert!(!matches!(update, LedgerUpdate::Unknown(_)), "{json}");
            // `LeverageType` writes the lowercase form it is sent as everywhere else.
            let expected = json.replace(r#""Cross""#, r#""cross""#);
            assert_eq!(serde_json::to_string(&update).unwrap(), expected);
        }
    }

    #[test]
    fn variants_sharing_a_shape_keep_their_type() {
        let parse = |json: &str| serde_json::from_str::<LedgerUpdate>(json).unwrap();
        assert!(matches!(
            parse(r#"{"type":"deployGasAuction","token":"HYPE","amount":"1.0"}"#),
            LedgerUpdate::DeployGasAuction(_)
        ));
        assert!(matches!(
            parse(&format!(
                r#"{{"type":"vaultDistribution","vault":"{A}","usdc":"1.0"}}"#
            )),
            LedgerUpdate::VaultDistribution(_)
        ));
        let LedgerUpdate::Liquidation(liquidation) = parse(
            r#"{"type":"liquidation","liquidatedNtlPos":"1.0","accountValue":"1.0","leverageType":"Isolated","liquidatedPositions":[]}"#,
        ) else {
            panic!("expected a liquidation");
        };
        assert_eq!(liquidation.leverage_type, LeverageType::Isolated);
    }

    #[test]
    fn an_unknown_type_is_kept_verbatim() {
        let json = r#"{"amount":"1.0","type":"somethingNew"}"#;
        let update: LedgerUpdate = serde_json::from_str(json).unwrap();
        let LedgerUpdate::Unknown(raw) = &update else {
            panic!("expected Unknown, got {update:?}");
        };
        assert_eq!(raw.get(), json);
        assert_eq!(serde_json::to_string(&update).unwrap(), json);
    }

    /// A known `type` whose fields no longer parse is an error, not `Unknown`, so a change to
    /// a modelled shape is noticed.
    #[test]
    fn a_known_type_with_a_changed_shape_is_an_error() {
        let changed = r#"{"type":"deposit","usdc":{"amount":"1.0"}}"#;
        assert!(serde_json::from_str::<LedgerUpdate>(changed).is_err());
    }

    #[test]
    fn entries_parse_inside_the_websocket_frame() {
        let json = format!(
            r#"{{"channel":"userNonFundingLedgerUpdates","data":{{"isSnapshot":true,"user":"{A}","nonFundingLedgerUpdates":[{{"time":1683243596849,"hash":"0x5a21","delta":{{"type":"deposit","usdc":"10.0"}}}},{{"time":1683243596850,"hash":"0x5a22","delta":{{"type":"somethingNew"}}}}]}}}}"#
        );
        let incoming: super::super::Incoming = serde_json::from_str(&json).unwrap();
        let super::super::Incoming::UserNonFundingLedgerUpdates { updates, .. } = incoming else {
            panic!("expected ledger updates");
        };
        assert!(matches!(updates[0].delta, LedgerUpdate::Deposit { .. }));
        assert!(matches!(updates[1].delta, LedgerUpdate::Unknown(_)));
    }
}
