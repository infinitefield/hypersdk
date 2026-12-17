//! Response types of info requests that had no model of their own.

use alloy::primitives::{Address, B128, U256};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_with::{DisplayFromStr, serde_as};

use super::{
    BasicOrder, ClearinghouseState, DeployAuctionStatus, MarginTable, PerpAssetCtx, RawJson, Side,
    SpotState, TwapState, VaultRelationship, WsSpotAssetCtx,
    api::{AbstractionMode, deserialize_abstraction, serialize_abstraction_api},
    deploy::TokenSpec,
    deserialize_tagged_or_unknown,
};
use crate::hypercore::{MarginMode, OutcomeInfo, OutcomeQuestion};

/// Metadata of one perp dex: its assets, margin tables and collateral token.
///
/// Returned by `meta`, and as the first half of `metaAndAssetCtxs`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerpMeta {
    /// Assets in index order. An asset's position is its index within the dex.
    pub universe: Vec<PerpAssetMeta>,
    /// Margin tables by ID, referenced by [`PerpAssetMeta::margin_table_id`].
    pub margin_tables: Vec<(u32, MarginTable)>,
    /// Spot token index of the dex's collateral.
    pub collateral_token: u32,
}

/// One asset of a [`PerpMeta`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerpAssetMeta {
    /// Coin name, prefixed with the dex for HIP-3 assets, e.g. `"xyz:XYZ100"`.
    pub name: String,
    pub sz_decimals: u32,
    pub max_leverage: u32,
    pub margin_table_id: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub only_isolated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub margin_mode: Option<MarginMode>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_delisted: bool,
    /// HIP-3 growth mode, which lowers fees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub growth_mode: Option<GrowthMode>,
    /// HIP-3 deployer fee scale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployer_fee_scale: Option<Decimal>,
    /// When the deployer fee scale last changed, as an ISO 8601 time without a zone, e.g.
    /// `"2026-01-20T16:37:37.464961308"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_fee_scale_change_time: Option<String>,
}

/// Whether HIP-3 growth mode is on for an asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GrowthMode {
    Enabled,
    Disabled,
}

/// Spot metadata: trading pairs and tokens.
///
/// Returned by `spotMeta`, and as the first half of `spotMetaAndAssetCtxs`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotMeta {
    pub universe: Vec<SpotPairMeta>,
    pub tokens: Vec<SpotTokenMeta>,
}

/// One trading pair of a [`SpotMeta`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotPairMeta {
    /// Base and quote token indices.
    pub tokens: [u32; 2],
    /// Pair name, e.g. `"PURR/USDC"`, or `"@<index>"` for non-canonical pairs.
    pub name: String,
    pub index: u32,
    pub is_canonical: bool,
}

/// One token of a [`SpotMeta`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotTokenMeta {
    pub name: String,
    pub sz_decimals: u32,
    pub wei_decimals: u32,
    pub index: u32,
    pub token_id: B128,
    pub is_canonical: bool,
    /// The linked HyperEVM contract, if any.
    pub evm_contract: Option<EvmContract>,
    pub full_name: Option<String>,
    pub deployer_trading_fee_share: Decimal,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployer_label: Option<String>,
}

/// The HyperEVM contract linked to a spot token.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvmContract {
    pub address: Address,
    /// EVM decimals minus the token's wei decimals.
    pub evm_extra_wei_decimals: i64,
}

/// Full annotation of a perp, from `perpAnnotation`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerpAnnotation {
    pub category: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
}

/// Short annotation of a perp, from `perpConciseAnnotations`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerpConciseAnnotation {
    pub category: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
}

/// A spot deployer's tokens in progress and the deploy gas auction, from `spotDeployState`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotDeployState {
    pub states: Vec<SpotDeployTokenState>,
    pub gas_auction: DeployAuctionStatus,
}

/// Deployment progress of one token in a [`SpotDeployState`].
#[serde_as]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotDeployTokenState {
    pub token: u32,
    pub spec: TokenSpec,
    pub full_name: Option<String>,
    pub deployer_trading_fee_share: Decimal,
    /// Pairs registered for the token.
    pub spots: Vec<u32>,
    pub max_supply: Option<Decimal>,
    pub hyperliquidity_genesis_balance: Decimal,
    /// Sum of all genesis balances, in wei.
    #[serde_as(as = "DisplayFromStr")]
    pub total_genesis_balance_wei: U256,
    /// Genesis balances by user.
    pub user_genesis_balances: Vec<(Address, Decimal)>,
    /// Genesis balances given to holders of existing tokens, by token index.
    pub existing_token_genesis_balances: Vec<(u32, Decimal)>,
    pub blacklist_users: Vec<Address>,
}

/// A staker's delegation event, from `delegatorHistory`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DelegatorEvent {
    pub time: u64,
    pub hash: String,
    pub delta: DelegatorDelta,
}

/// What changed in a [`DelegatorEvent`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DelegatorDelta {
    /// HYPE moved from spot into staking.
    CDeposit { amount: Decimal },
    /// HYPE delegated to, or undelegated from, a validator.
    Delegate {
        validator: Address,
        amount: Decimal,
        is_undelegate: bool,
    },
    /// HYPE withdrawn from staking to spot.
    Withdrawal {
        amount: Decimal,
        phase: WithdrawalPhase,
    },
}

/// Stage of a staking withdrawal, which takes days to finalize.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WithdrawalPhase {
    Initiated,
    Finalized,
}

/// A staking reward, from `delegatorRewards`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegatorReward {
    pub time: u64,
    pub source: DelegatorRewardSource,
    pub total_amount: Decimal,
}

/// Where a [`DelegatorReward`] came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DelegatorRewardSource {
    /// Rewards for delegating.
    Delegation,
    /// A validator's commission.
    Commission,
}

/// State of a borrow/lend reserve, from `borrowLendReserveState`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BorrowLendReserveState {
    pub borrow_yearly_rate: Decimal,
    pub supply_yearly_rate: Decimal,
    pub balance: Decimal,
    pub utilization: Decimal,
    pub oracle_px: Decimal,
    /// Loan-to-value ratio the token counts for as collateral.
    pub ltv: Decimal,
    pub total_supplied: Decimal,
    pub total_borrowed: Decimal,
}

/// A vault a user leads, from `leadingVaults`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeadingVault {
    pub address: Address,
    pub name: String,
}

/// A subaccount with its state on every perp dex, from `subAccounts2`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubAccountAllDexs {
    pub name: String,
    pub sub_account_user: Address,
    pub master: Address,
    /// Clearinghouse state by dex name. The default dex is `""`.
    pub dex_to_clearinghouse_state: Vec<(String, ClearinghouseState)>,
    pub spot_state: SpotState,
    #[serde(
        serialize_with = "serialize_abstraction_api",
        deserialize_with = "deserialize_abstraction"
    )]
    pub abstraction: AbstractionMode,
}

/// A validator and its recent performance, from `validatorSummaries`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidatorSummary {
    pub validator: Address,
    pub signer: Address,
    pub name: String,
    pub description: String,
    pub n_recent_blocks: u64,
    /// Stake in HYPE wei (8 decimals).
    pub stake: u64,
    pub is_jailed: bool,
    /// Unix time in milliseconds after which a jailed validator can unjail.
    pub unjailable_after: Option<u64>,
    pub is_active: bool,
    pub commission: Decimal,
    /// Stats by period: `"day"`, `"week"` and `"month"`.
    #[serde(default)]
    pub stats: Vec<(String, ValidatorStats)>,
}

/// Performance of a validator over one period, in a [`ValidatorSummary`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidatorStats {
    pub uptime_fraction: Decimal,
    pub predicted_apr: Decimal,
    pub n_samples: u64,
}

/// A user's borrow/lend positions and account health, from `borrowLendUserState`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BorrowLendUserState {
    /// Positions by spot token index.
    pub token_to_state: Vec<(u32, BorrowLendTokenState)>,
    pub health: BorrowLendHealth,
    /// Collateral over requirement. `None` when nothing is borrowed.
    pub health_factor: Option<Decimal>,
}

/// A user's borrow and supply of one token, in a [`BorrowLendUserState`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BorrowLendTokenState {
    pub borrow: BorrowLendBalance,
    pub supply: BorrowLendBalance,
}

/// One side of a [`BorrowLendTokenState`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BorrowLendBalance {
    /// Amount without interest.
    pub basis: Decimal,
    /// Amount with interest accrued.
    pub value: Decimal,
}

/// Health of a borrow/lend account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, derive_more::Display)]
#[serde(rename_all = "camelCase")]
pub enum BorrowLendHealth {
    /// Collateral covers the debt.
    #[display("healthy")]
    Healthy,
    /// The health factor is near the liquidation threshold.
    #[display("atRisk")]
    AtRisk,
    /// The debt is being liquidated through the order book.
    #[display("marketLiquidatable")]
    MarketLiquidatable,
    /// The debt is taken over by the liquidator vault.
    #[display("backstopLiquidatable")]
    BackstopLiquidatable,
}

/// Interest a user paid and earned on one token over a period, from
/// `userBorrowLendInterest`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BorrowLendInterest {
    /// Start of the period, Unix time in milliseconds.
    pub time: u64,
    /// Token name, e.g. `"USDC"`.
    pub token: String,
    /// Interest paid on borrows.
    pub borrow: Decimal,
    /// Interest earned on supply.
    pub supply: Decimal,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n_samples: Option<u64>,
}

/// A resting order, from `openOrders`.
///
/// Leaner than [`BasicOrder`](super::BasicOrder), which `frontendOpenOrders` returns.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimpleOpenOrder {
    pub coin: String,
    pub side: Side,
    pub limit_px: Decimal,
    pub sz: Decimal,
    pub oid: u64,
    /// Unix time in milliseconds when the order was placed.
    pub timestamp: u64,
    pub orig_sz: Decimal,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloid: Option<B128>,
}

/// A HIP-4 outcome template, from `outcomeTemplates`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutcomeTemplate {
    pub id: String,
    pub role: OutcomeTemplateRole,
    /// Display name, with `{keyword}` placeholders.
    pub name: String,
    /// Description, with `{keyword}` placeholders.
    pub description: String,
    /// Keywords and their value types, e.g. `("dateTime", "dateTime")` or
    /// `("shortNameA", "shortString")`.
    pub keywords: Vec<(String, String)>,
}

/// What an [`OutcomeTemplate`] deploys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum OutcomeTemplateRole {
    /// A question that named outcomes are attached to.
    Question,
    /// A named outcome of a question built from the `parent` template.
    QuestionOutcome { parent: String },
    /// A single market with two sides, named with `{keyword}` placeholders.
    StandaloneOutcome { side_names: Vec<String> },
}

/// A user's referral state and rewards, from `referral`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Referral {
    /// Who referred the user, if anyone.
    pub referred_by: Option<ReferredBy>,
    pub cum_vlm: Decimal,
    pub unclaimed_rewards: Decimal,
    pub claimed_rewards: Decimal,
    pub builder_rewards: Decimal,
    /// The user's progress as a referrer.
    pub referrer_state: ReferrerState,
    pub reward_history: Vec<RewardHistoryEntry>,
    /// The same totals broken down by spot token index.
    pub token_to_state: Vec<(u32, ReferralTokenState)>,
}

/// The referrer and code a user signed up with, in a [`Referral`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReferredBy {
    pub referrer: Address,
    pub code: String,
}

/// A user's progress as a referrer, in a [`Referral`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "stage", content = "data", rename_all = "camelCase")]
pub enum ReferrerState {
    /// The user has a code and earns from referrals.
    Ready(ReferralState),
    /// The user can create a code.
    NeedToCreateCode,
    /// The user has to trade more before creating a code.
    #[serde(rename_all = "camelCase")]
    NeedToTrade {
        /// Volume still required.
        required: Decimal,
    },
}

/// A referrer's code and referred users, in [`ReferrerState::Ready`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReferralState {
    pub code: String,
    pub n_referrals: u64,
    pub referral_states: Vec<ReferredUser>,
}

/// A user brought in by a referrer, in a [`ReferralState`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReferredUser {
    pub user: Address,
    /// Unix time in milliseconds when the user joined.
    pub time_joined: u64,
    #[serde(flatten)]
    pub totals: ReferralRewardState,
    /// The same totals by spot token index.
    pub token_to_state: Vec<(u32, ReferralRewardState)>,
}

/// Volume and fees of a referred user.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReferralRewardState {
    pub cum_vlm: Decimal,
    /// Fees the referred user was rebated since being referred.
    pub cum_rewarded_fees_since_referred: Decimal,
    /// Fees paid to the referrer from the referred user's trades.
    pub cum_fees_rewarded_to_referrer: Decimal,
}

/// A user's referral totals in one token, in [`Referral::token_to_state`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReferralTokenState {
    pub cum_vlm: Decimal,
    pub unclaimed_rewards: Decimal,
    pub claimed_rewards: Decimal,
    pub builder_rewards: Decimal,
}

/// A referral reward, in [`Referral::reward_history`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewardHistoryEntry {
    pub earned: Decimal,
    pub vlm: Decimal,
    pub referral_vlm: Decimal,
    /// Unix time in milliseconds.
    pub time: u64,
}

/// A vault created in the last two hours, from `vaultSummaries`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultSummary {
    pub name: String,
    pub vault_address: Address,
    pub leader: Address,
    pub tvl: Decimal,
    pub is_closed: bool,
    pub relationship: VaultRelationship,
    /// Unix time in milliseconds.
    pub create_time_millis: u64,
}

/// A pending validator vote on an L1 governance action, from `validatorL1Votes`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidatorL1Vote {
    /// Unix time in milliseconds when the vote expires.
    pub expire_time: u64,
    /// The action voted on.
    ///
    /// Kept raw: the endpoint has answered `[]` on mainnet and testnet whenever checked, so
    /// none of its shapes has been seen live.
    pub action: RawJson,
}

/// Aggregate account and market snapshot for the frontend, from `webData2`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebData2 {
    pub clearinghouse_state: ClearinghouseState,
    pub leading_vaults: Vec<LeadingVault>,
    pub total_vault_equity: Decimal,
    pub open_orders: Vec<BasicOrder>,
    pub agent_address: Option<Address>,
    /// Unix time in milliseconds until which the agent is valid.
    pub agent_valid_until: Option<u64>,
    pub cum_ledger: Decimal,
    pub meta: PerpMeta,
    /// Asset contexts aligned with [`PerpMeta::universe`].
    pub asset_ctxs: Vec<PerpAssetCtx>,
    /// Unix time in milliseconds.
    pub server_time: u64,
    pub is_vault: bool,
    pub user: Address,
    /// Active TWAP orders by TWAP ID.
    pub twap_states: Vec<(u64, TwapState)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spot_state: Option<SpotState>,
    pub spot_asset_ctxs: Vec<WsSpotAssetCtx>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opt_out_of_spot_dusting: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub perps_at_open_interest_cap: Option<Vec<String>>,
}

/// Aggregate account snapshot for the frontend, from the `webData3` subscription.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebData3 {
    pub user_state: WebData3UserState,
    /// One entry per perp dex, in the order of `perpDexs`, the default dex first.
    pub perp_dex_states: Vec<WebData3PerpDexState>,
}

/// Account details in a [`WebData3`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebData3UserState {
    pub agent_address: Option<Address>,
    /// Unix time in milliseconds until which the agent is valid.
    pub agent_valid_until: Option<u64>,
    pub cum_ledger: Decimal,
    /// Unix time in milliseconds.
    pub server_time: u64,
    pub is_vault: bool,
    pub user: Address,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opt_out_of_spot_dusting: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dex_abstraction_enabled: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "optional_abstraction"
    )]
    pub abstraction: Option<AbstractionMode>,
}

/// The account's state on one perp dex, in a [`WebData3`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebData3PerpDexState {
    pub total_vault_equity: Decimal,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub perps_at_open_interest_cap: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leading_vaults: Option<Vec<LeadingVault>>,
}

/// A change to the HIP-4 outcome markets, from the `outcomeMetaUpdates` subscription.
///
/// An update the SDK does not know yet is kept as [`OutcomeMetaUpdate::Unknown`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(remote = "Self")]
#[serde(rename_all = "camelCase")]
pub enum OutcomeMetaUpdate {
    /// An outcome was listed.
    OutcomeCreated(OutcomeInfo),
    /// An outcome settled, by outcome ID.
    OutcomeSettled(u32),
    /// A question was created or changed.
    QuestionUpdated(OutcomeQuestion),
    /// A question settled, by question ID.
    QuestionSettled(u32),
    /// An update of a kind the SDK does not model yet, kept as the raw JSON object.
    #[serde(skip)]
    Unknown(RawJson),
}

impl Serialize for OutcomeMetaUpdate {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Unknown(raw) => raw.serialize(serializer),
            known => Self::serialize(known, serializer),
        }
    }
}

impl<'de> Deserialize<'de> for OutcomeMetaUpdate {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_tagged_or_unknown(deserializer, |json| Self::deserialize(json), Self::Unknown)
    }
}

/// An optional [`AbstractionMode`] as its API string.
mod optional_abstraction {
    use serde::{Deserialize, Deserializer, Serializer};

    use super::AbstractionMode;

    pub(super) fn serialize<S: Serializer>(
        mode: &Option<AbstractionMode>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match mode {
            Some(mode) => serializer.serialize_str(mode.api_str()),
            None => serializer.serialize_none(),
        }
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<AbstractionMode>, D::Error> {
        Option::<String>::deserialize(deserializer)?
            .map(|mode| AbstractionMode::from_api_str(&mode).map_err(serde::de::Error::custom))
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hypercore::types::{StakingLink, TwapHistory};

    const A: &str = "0x0000000000000000000000000000000000000001";

    /// Parses `json`, then checks it writes back the same compact JSON.
    fn round_trip<T: serde::de::DeserializeOwned + Serialize>(json: &str) -> T {
        let parsed: T = serde_json::from_str(json).unwrap();
        assert_eq!(serde_json::to_string(&parsed).unwrap(), json);
        parsed
    }

    #[test]
    fn referrer_state_covers_every_stage() {
        let ready: ReferrerState = round_trip(&format!(
            r#"{{"stage":"ready","data":{{"code":"CODE","nReferrals":1,"referralStates":[{{"user":"{A}","timeJoined":1768503895443,"cumVlm":"465012.15","cumRewardedFeesSinceReferred":"291.8","cumFeesRewardedToReferrer":"20.0","tokenToState":[[0,{{"cumVlm":"465012.15","cumRewardedFeesSinceReferred":"291.8","cumFeesRewardedToReferrer":"20.0"}}]]}}]}}}}"#
        ));
        let ReferrerState::Ready(state) = ready else {
            panic!("expected Ready");
        };
        assert_eq!(state.referral_states[0].token_to_state[0].0, 0);

        round_trip::<ReferrerState>(r#"{"stage":"needToCreateCode"}"#);
        let trade: ReferrerState =
            round_trip(r#"{"stage":"needToTrade","data":{"required":"10000.0"}}"#);
        assert!(matches!(trade, ReferrerState::NeedToTrade { .. }));
    }

    #[test]
    fn outcome_template_roles() {
        let parse = |json: &str| serde_json::from_str::<OutcomeTemplateRole>(json).unwrap();
        assert_eq!(parse(r#""question""#), OutcomeTemplateRole::Question);
        assert_eq!(
            parse(r#"{"questionOutcome":{"parent":"election"}}"#),
            OutcomeTemplateRole::QuestionOutcome {
                parent: "election".into()
            }
        );
        let template: OutcomeTemplate = round_trip(
            r#"{"id":"headToHead","role":{"standaloneOutcome":{"sideNames":["{a}","{b}"]}},"name":"{a} v {b}","description":"d","keywords":[["a","shortString"],["b","shortString"]]}"#,
        );
        assert_eq!(template.keywords[0], ("a".into(), "shortString".into()));
    }

    #[test]
    fn delegator_deltas() {
        let events: Vec<DelegatorEvent> = round_trip(&format!(
            r#"[{{"time":1,"hash":"0x01","delta":{{"cDeposit":{{"amount":"5.0"}}}}}},{{"time":2,"hash":"0x02","delta":{{"delegate":{{"validator":"{A}","amount":"5.0","isUndelegate":false}}}}}},{{"time":3,"hash":"0x03","delta":{{"withdrawal":{{"amount":"70.0","phase":"initiated"}}}}}}]"#
        ));
        assert!(matches!(
            events[2].delta,
            DelegatorDelta::Withdrawal {
                phase: WithdrawalPhase::Initiated,
                ..
            }
        ));
    }

    #[test]
    fn spot_deploy_state_keeps_large_wei_totals() {
        let state: SpotDeployState = round_trip(&format!(
            r#"{{"states":[{{"token":2885,"spec":{{"name":"TEST","szDecimals":2,"weiDecimals":8}},"fullName":null,"deployerTradingFeeShare":"1.0","spots":[2754],"maxSupply":"184467440737.0955200195","hyperliquidityGenesisBalance":"0.0","totalGenesisBalanceWei":"18446744073709551615","userGenesisBalances":[["{A}","184467440737.0955200195"]],"existingTokenGenesisBalances":[],"blacklistUsers":[]}}],"gasAuction":{{"startTimeSeconds":1,"durationSeconds":2,"startGas":"500.0","currentGas":"500.0","endGas":null}}}}"#
        ));
        assert_eq!(
            state.states[0].total_genesis_balance_wei,
            U256::from(u64::MAX)
        );
    }

    #[test]
    fn perp_meta_reads_hip3_fields() {
        let meta: PerpMeta = round_trip(
            r#"{"universe":[{"name":"xyz:ABC","szDecimals":2,"maxLeverage":10,"marginTableId":10,"marginMode":"strictIsolated","isDelisted":true,"growthMode":"enabled","deployerFeeScale":"1.0","lastFeeScaleChangeTime":"2026-01-20T16:37:37.464961308"}],"marginTables":[[10,{"description":"","marginTiers":[{"lowerBound":"0.0","maxLeverage":10}]}]],"collateralToken":0}"#,
        );
        let asset = &meta.universe[0];
        assert_eq!(asset.margin_mode, Some(MarginMode::StrictIsolated));
        assert_eq!(asset.growth_mode, Some(GrowthMode::Enabled));
        assert!(asset.is_delisted);
    }

    #[test]
    fn simple_open_orders() {
        let orders: Vec<SimpleOpenOrder> = round_trip(
            r#"[{"coin":"BTC","side":"B","limitPx":"90000.0","sz":"0.1","oid":42,"timestamp":1797491704083,"origSz":"0.2","cloid":"0x00000000000000000000000000000001"},{"coin":"@1","side":"A","limitPx":"0.5","sz":"10.0","oid":43,"timestamp":1797491704084,"origSz":"10.0"}]"#,
        );
        assert_eq!(orders[0].side, Side::Bid);
        assert!(orders[1].cloid.is_none());
    }

    #[test]
    fn borrow_lend_user_state_and_interest() {
        let state: BorrowLendUserState = round_trip(
            r#"{"tokenToState":[[0,{"borrow":{"basis":"17267.37","value":"17339.4"},"supply":{"basis":"0.0","value":"0.0"}}]],"health":"atRisk","healthFactor":"1.25"}"#,
        );
        assert_eq!(state.health, BorrowLendHealth::AtRisk);
        assert_eq!(
            state.token_to_state[0].1.borrow.value.to_string(),
            "17339.4"
        );
        let idle: BorrowLendUserState =
            round_trip(r#"{"tokenToState":[],"health":"healthy","healthFactor":null}"#);
        assert!(idle.health_factor.is_none());

        let interest: Vec<BorrowLendInterest> = round_trip(
            r#"[{"time":1792195200000,"token":"USDC","borrow":"0.066","supply":"0.0","nSamples":5},{"time":1792281600000,"token":"USDC","borrow":"0.35","supply":"0.0"}]"#,
        );
        assert_eq!(interest[0].n_samples, Some(5));
        assert_eq!(interest[1].n_samples, None);
    }

    #[test]
    fn twap_history_from_the_info_request() {
        let history: Vec<TwapHistory> = serde_json::from_str(&format!(
            r#"[{{"time":1778257782,"state":{{"coin":"BTC","user":"{A}","side":"B","sz":"1.0","executedSz":"0.5","executedNtl":"45000.0","minutes":30,"reduceOnly":false,"randomize":true,"timestamp":1778257719613,"trigger":null,"stopPx":null}},"status":{{"status":"terminated"}},"twapId":981}}]"#
        ))
        .unwrap();
        assert_eq!(history[0].twap_id, Some(981));
        assert_eq!(history[0].time, 1778257782);
    }

    #[test]
    fn staking_link_in_both_directions() {
        let trading: StakingLink =
            round_trip(&format!(r#"{{"type":"tradingUser","stakingUser":"{A}"}}"#));
        assert!(matches!(trading, StakingLink::TradingUser { .. }));
        let staking: StakingLink =
            round_trip(&format!(r#"{{"type":"stakingUser","tradingUser":"{A}"}}"#));
        assert!(matches!(staking, StakingLink::StakingUser { .. }));
    }

    #[test]
    fn sub_account_abstraction_reads_the_api_string() {
        let sub: SubAccountAllDexs = serde_json::from_str(&format!(
            r#"{{"name":"a","subAccountUser":"{A}","master":"{A}","dexToClearinghouseState":[],"spotState":{{"balances":[]}},"abstraction":"disabled"}}"#
        ))
        .unwrap();
        assert_eq!(sub.abstraction, AbstractionMode::Standard);
    }
}
