//! HTTP client for HyperCore API interactions.
//!
//! This module provides the HTTP client for placing orders, querying balances,
//! managing positions, and performing asset transfers on Hyperliquid.
//!
//! # Examples
//!
//! ## Query User Balances
//!
//! ```no_run
//! use hypersdk::hypercore;
//! use hypersdk::Address;
//!
//! # async fn example() -> anyhow::Result<()> {
//! let client = hypercore::mainnet();
//! let user: Address = "0x...".parse()?;
//! let balances = client.user_balances(user).await?;
//!
//! for balance in balances {
//!     println!("{}: {}", balance.coin, balance.total);
//! }
//! # Ok(())
//! # }
//! ```
//!
//! ## Place Orders
//!
//! ```no_run
//! use hypersdk::hypercore::{self, types::*, PrivateKeySigner};
//!
//! # async fn example() -> anyhow::Result<()> {
//! let client = hypercore::mainnet();
//! let signer: PrivateKeySigner = "your_key".parse()?;
//!
//! // Note: This example shows the structure but cannot run without
//! // the rust_decimal_macros::dec!() macro and chrono clock feature.
//! // In real usage, replace with actual decimal values and timestamp.
//! # Ok(())
//! # }
//! ```

use std::{
    collections::{HashMap, VecDeque},
    time::Duration,
};

use alloy::{
    primitives::{Address, Bytes},
    signers::{Signer, SignerSync},
};
use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, Utc};
use rust_decimal::{Decimal, prelude::ToPrimitive};
use serde::Deserialize;
use url::Url;

use super::{ApiError, AssetTarget, HttpError, error::parse_retry_after, signing::*};
use crate::hypercore::{
    ActionError, ApiAgent, Builder, CandleInterval, Chain, Cloid, Dex, GossipPriorityAuctionStatus,
    Market, MultiSigConfig, OidOrCloid, OutcomeMeta, PerpMarket, SettledOutcome, Signature,
    SpotMarket, SpotToken,
    api::{
        Action, ActionRequest, AddressEncoding, ApproveAgent, ApproveBuilderFee, Aqav2Role,
        AuthorizeAqav2Role, BorrowLendAction, CDepositAction, CSignerAction, CValidatorAction,
        CWithdrawAction, ConvertToMultiSigUser, CreateVault, FinalizeEvmContract,
        FinalizeEvmContractInput, GossipPriorityBid, Hip3LiquidatorTransferAction,
        LinkStakingUserAction, ModifyAction, MultiSigAction, OkResponse, Response,
        SendToEvmWithDataAction, SignersConfig, SpotUserAction,
        StakingLinkDisableTradingUserAction, SubAccountModify, SubAccountSpotTransfer,
        SubAccountTransfer, ToggleSpotDusting, TokenDelegateAction, TopUpIsolatedOnlyMargin,
        TrailingStop, TwapOrderParams, UpdateIsolatedMargin, UpdateLeverage,
        UsdClassTransferAction, UserOutcomeAction, UserPortfolioMarginAction, ValidatorL1Stream,
        VaultDistribute, VaultModify, VaultTransfer, Withdraw3Action,
    },
    deploy::{ActivateOutcomeDeployer, OutcomeDeploy, PerpDeployAction, SpotDeployAction},
    mainnet_url, testnet_url,
    types::{
        AbstractionMode, ActiveAssetData, AgentSendAsset, BasicOrder, BatchCancel,
        BatchCancelCloid, BatchModify, BatchOrder, BorrowLendInterest, BorrowLendReserveState,
        BorrowLendUserState, ClearinghouseState, Delegation, DelegatorEvent, DelegatorReward,
        DelegatorSummary, DeployAuctionStatus, ExchangeStatus, Fill, FundingRate, InfoRequest,
        L2Book, LeadingVault, LedgerEntry, LegalCheck, MarginTable, OrderGrouping, OrderRequest,
        OrderResponseStatus, OrderTypePlacement, OrderUpdate, OutcomeTemplate, PerpAnnotation,
        PerpAssetCtx, PerpConciseAnnotation, PerpDexDetails, PerpDexLimits, PerpDexStatus,
        PerpMeta, PreTransferCheck, PredictedFundingVenue, Referral, ScheduleCancel, SendAsset,
        SendToken, SimpleOpenOrder, SpotDeployState, SpotMeta, SpotSend, SubAccount,
        SubAccountAllDexs, TimeInForce, TokenDetails, Trade, TwapHistory, TwapSliceFill, UsdSend,
        UsdcRouting, UserBalance, UserFees, UserFundingEntry, UserRateLimit, UserRole,
        UserSetAbstractionAction, UserStarState, UserVaultEquity, ValidatorL1Vote,
        ValidatorSummary, VaultDetails, VaultPortfolio, VaultSummary, WebData2, WsSpotAssetCtx,
    },
};

/// HTTP client for HyperCore API.
///
/// Provides methods for trading, querying market data, managing positions,
/// and performing asset transfers.
///
/// # Example
///
/// ```
/// use hypersdk::hypercore;
///
/// let client = hypercore::mainnet();
/// // Use client for API calls
/// ```
pub struct Client {
    http_client: reqwest::Client,
    base_url: Url,
    chain: Chain,
}

impl Client {
    /// Creates a new HTTP client for the specified chain.
    ///
    /// The base URL is automatically determined based on the chain:
    /// - `Chain::Mainnet`: `https://api.hyperliquid.xyz`
    /// - `Chain::Testnet`: `https://api.hyperliquid-testnet.xyz`
    ///
    /// All actions signed by this client will use chain-specific values:
    /// - Agent source field: `"a"` for mainnet, `"b"` for testnet
    /// - Multisig chain ID: `"0x66eee"` for mainnet, `"0x66eef"` for testnet
    ///
    /// # Example
    ///
    /// ```
    /// use hypersdk::hypercore::{HttpClient, Chain};
    ///
    /// // Create a mainnet client
    /// let mainnet_client = HttpClient::new(Chain::Mainnet);
    ///
    /// // Create a testnet client
    /// let testnet_client = HttpClient::new(Chain::Testnet);
    /// ```
    pub fn new(chain: Chain) -> Self {
        let base_url = if chain.is_mainnet() {
            mainnet_url()
        } else {
            testnet_url()
        };

        let http_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .tcp_nodelay(true)
            .build()
            .unwrap();

        Self {
            http_client,
            base_url,
            chain,
        }
    }

    /// Sets a custom base URL for this client.
    ///
    /// This is useful when connecting to a custom Hyperliquid node or proxy.
    /// The chain configuration is preserved.
    ///
    /// # Example
    ///
    /// ```
    /// use hypersdk::hypercore::{HttpClient, Chain};
    /// use url::Url;
    ///
    /// let custom_url: Url = "https://my-custom-node.example.com".parse().unwrap();
    /// let client = HttpClient::new(Chain::Mainnet)
    ///     .with_url(custom_url);
    /// ```
    pub fn with_url(self, base_url: Url) -> Self {
        Self { base_url, ..self }
    }

    /// Sets a custom [`reqwest::Client`] for HTTP requests.
    ///
    /// Use this when you need custom configuration such as proxies, custom TLS settings,
    /// connection pooling, or timeout policies.
    #[must_use]
    pub fn with_http_client(self, http_client: reqwest::Client) -> Self {
        Self {
            http_client,
            ..self
        }
    }

    /// Returns the chain this client is configured for.
    #[must_use]
    pub const fn chain(&self) -> Chain {
        self.chain
    }

    /// Creates a WebSocket connection using the same base URL as this HTTP client.
    ///
    /// # Example
    ///
    /// ```
    /// use hypersdk::hypercore;
    /// use futures::StreamExt;
    ///
    /// # async fn example() {
    /// let client = hypercore::mainnet();
    /// let mut ws = client.websocket();
    /// // Subscribe and process messages
    /// # }
    /// ```
    #[cfg(feature = "ws")]
    pub fn websocket(&self) -> super::WebSocket {
        let mut url = self.base_url.clone();
        let _ = url.set_scheme("wss");
        url.set_path("/ws");
        super::WebSocket::new(url)
    }

    /// Creates a WebSocket connection without TLS (uses `ws://` instead of `wss://`).
    ///
    /// Useful for testing or local development.
    #[cfg(feature = "ws")]
    pub fn websocket_no_tls(&self) -> super::WebSocket {
        let mut url = self.base_url.clone();
        let _ = url.set_scheme("ws");
        url.set_path("/ws");
        super::WebSocket::new(url)
    }

    /// Fetches all available perpetual futures markets.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let perps = client.perps().await?;
    ///
    /// for market in perps {
    ///     println!("{}: {}x leverage", market.name, market.max_leverage);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn perps(&self) -> Result<Vec<PerpMarket>> {
        super::perp_markets(self.base_url.clone(), self.http_client.clone(), None).await
    }

    /// Fetches perpetual markets from a specific DEX.
    ///
    /// Returns a list of perpetual futures markets available on the specified DEX.
    /// Use this when you want to query markets from a specific exchange rather than
    /// the default Hyperliquid DEX.
    ///
    /// # Parameters
    ///
    /// - `dex`: The DEX to query markets from
    ///
    /// # Example
    ///
    /// ```no_run
    /// # use hypersdk::hypercore;
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    ///
    /// // Get available DEXes
    /// let dexes = client.perp_dexes().await?;
    ///
    /// // Query markets from a specific DEX
    /// if let Some(dex) = dexes.first() {
    ///     let markets = client.perps_from(dex.clone()).await?;
    ///     for market in markets {
    ///         println!("{}: {}x leverage", market.name, market.max_leverage);
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn perps_from(&self, dex: Dex) -> Result<Vec<PerpMarket>> {
        super::perp_markets(self.base_url.clone(), self.http_client.clone(), Some(dex)).await
    }

    /// Fetches all available perpetual futures DEXes.
    ///
    /// Returns a list of all DEXes that offer perpetual futures trading on Hyperliquid.
    /// Each DEX has a unique name and index.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # use hypersdk::hypercore;
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let dexes = client.perp_dexes().await?;
    ///
    /// for dex in dexes {
    ///     println!("DEX: {}", dex.name());
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn perp_dexes(&self) -> Result<Vec<Dex>> {
        super::perp_dexes(self.base_url.clone(), self.http_client.clone()).await
    }

    /// Misspelled alias of [`Self::perp_dexes`].
    #[deprecated(since = "0.2.9", note = "use perp_dexes instead")]
    pub async fn perp_dexs(&self) -> Result<Vec<Dex>> {
        self.perp_dexes().await
    }

    /// Fetches all available spot markets.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let spots = client.spot().await?;
    ///
    /// for market in spots {
    ///     println!("{}", market.symbol());
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn spot(&self) -> Result<Vec<SpotMarket>> {
        super::spot_markets(self.base_url.clone(), self.http_client.clone()).await
    }

    /// Fetches all available spot tokens.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let tokens = client.spot_tokens().await?;
    ///
    /// for token in tokens {
    ///     println!("{}: {} decimals", token.name, token.sz_decimals);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn spot_tokens(&self) -> Result<Vec<SpotToken>> {
        super::spot_tokens(self.base_url.clone(), self.http_client.clone()).await
    }

    /// Fetches outcome market metadata.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::testnet();
    /// let meta = client.outcome_meta().await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn outcome_meta(&self) -> Result<OutcomeMeta> {
        super::outcome_meta(self.base_url.clone(), self.http_client.clone()).await
    }

    /// Fetch all outcome markets, one per side.
    ///
    /// Returns a list of [`super::OutcomeMarket`] with the market index
    /// derived from outcome ID and side position.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::testnet();
    /// let markets = client.outcomes().await?;
    /// for m in markets {
    ///     println!("{}: O{} {} (market {})", m.coin(), m.info.outcome, m.side, m.market);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn outcomes(&self) -> Result<Vec<super::OutcomeMarket>> {
        super::outcomes(self.base_url.clone(), self.http_client.clone()).await
    }

    /// Send an info request to `/info` and deserialize the JSON response.
    ///
    /// `label` prefixes the error messages and should name the calling endpoint
    /// (e.g., `"open_orders"`, `"user_balances"`).
    pub(crate) async fn send_info_request<R>(
        &self,
        label: &str,
        req: &impl serde::Serialize,
    ) -> Result<R>
    where
        R: for<'de> Deserialize<'de>,
    {
        let request = self.http_client.post(self.url("/info")).json(req);
        post_json(request, Some(label)).await
    }

    /// Returns all open orders for a user.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    /// use hypersdk::Address;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let user: Address = "0x...".parse()?;
    /// let orders = client.open_orders(user, None).await?;
    ///
    /// for order in orders {
    ///     println!("{} {} @ {}", order.side, order.sz, order.limit_px);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn open_orders(
        &self,
        user: Address,
        dex_name: Option<String>,
    ) -> Result<Vec<BasicOrder>> {
        let req = InfoRequest::FrontendOpenOrders {
            user,
            dex: dex_name,
        };
        self.send_info_request("open_orders", &req).await
    }

    /// Returns mid prices for all perpetual markets.
    ///
    /// Returns a map of market name to mid price.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let mids = client.all_mids(None).await?;
    ///
    /// for (market, price) in mids {
    ///     println!("{}: {}", market, price);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn all_mids(&self, dex_name: Option<String>) -> Result<HashMap<String, Decimal>> {
        let req = InfoRequest::AllMids { dex: dex_name };
        self.send_info_request("all_mids", &req).await
    }

    /// Retrieves historical orders for a user.
    ///
    /// Returns all past (non-open) orders, including filled, canceled, and expired orders.
    pub async fn historical_orders(&self, user: Address) -> Result<Vec<OrderUpdate<BasicOrder>>> {
        let req = InfoRequest::HistoricalOrders { user };
        self.send_info_request("historical_orders", &req).await
    }

    /// Returns the user's fills.
    ///
    /// Retrieves all trade fills (executed orders) for a user, including the fill price, size,
    /// side, and associated order ID.
    pub async fn user_fills(&self, user: Address) -> Result<Vec<Fill>> {
        let req = InfoRequest::UserFills {
            user,
            aggregate_by_time: None,
        };
        self.send_info_request("user_fills", &req).await
    }

    /// Returns the user's fills filtered by time range.
    ///
    /// Retrieves all trade fills for a user within the specified time window.
    /// This is useful for P&L calculation and trade history analysis.
    ///
    /// # Parameters
    ///
    /// - `user`: The address to query fills for
    /// - `start_time`: Start timestamp in milliseconds (inclusive)
    /// - `end_time`: Optional end timestamp in milliseconds (inclusive). Defaults to now if `None`.
    pub async fn user_fills_by_time(
        &self,
        user: Address,
        start_time: u64,
        end_time: Option<u64>,
    ) -> Result<Vec<Fill>> {
        let req = InfoRequest::UserFillsByTime {
            user,
            start_time,
            end_time,
            aggregate_by_time: None,
        };
        self.send_info_request("user_fills_by_time", &req).await
    }

    /// Returns the status of an order.
    ///
    /// Checks whether an order is still open, filled, canceled, or unknown.
    /// Returns `None` if the order ID is not found.
    ///
    /// # Parameters
    ///
    /// - `user`: The address that placed the order
    /// - `oid`: Either an exchange-assigned order ID (OID) or a client-assigned order ID (CLOID)
    pub async fn order_status(
        &self,
        user: Address,
        oid: OidOrCloid,
    ) -> Result<Option<OrderUpdate<BasicOrder>>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        #[serde(tag = "status")]
        enum Response {
            Order { order: OrderUpdate<BasicOrder> },
            UnknownOid,
        }

        let req = InfoRequest::OrderStatus { user, oid };
        let data: Response = self.send_info_request("order_status", &req).await?;

        Ok(match data {
            Response::Order { order } => Some(order),
            Response::UnknownOid => None,
        })
    }

    /// Returns historical candlestick data for a market.
    ///
    /// Retrieves OHLCV (Open, High, Low, Close, Volume) candlestick data for the specified
    /// market and time range. Only the most recent 5000 candles are available.
    ///
    /// # Parameters
    ///
    /// - `coin`: Market symbol (e.g., "BTC", "ETH"). For HIP-3 assets, prefix with dex name (e.g., "xyz:XYZ100")
    /// - `interval`: Candle interval (e.g., "1m", "15m", "1h", "1d")
    /// - `start_time`: Start time in milliseconds
    /// - `end_time`: End time in milliseconds
    ///
    /// # Available Intervals
    ///
    /// - Minutes: 1m, 3m, 5m, 15m, 30m
    /// - Hours: 1h, 2h, 4h, 8h, 12h
    /// - Days: 1d, 3d, 1w, 1M
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore::{self, CandleInterval};
    /// use chrono::{Utc, Duration};
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    ///
    /// // Get last 100 15-minute candles
    /// let end_time = Utc::now().timestamp_millis() as u64;
    /// let start_time = (Utc::now() - Duration::hours(25)).timestamp_millis() as u64;
    ///
    /// let candles = client
    ///     .candle_snapshot("BTC", CandleInterval::FifteenMinutes, start_time, end_time)
    ///     .await?;
    ///
    /// for candle in candles {
    ///     println!("BTC: O:{} H:{} L:{} C:{} V:{}",
    ///         candle.open, candle.high, candle.low, candle.close, candle.volume);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn candle_snapshot(
        &self,
        coin: impl Into<String>,
        interval: CandleInterval,
        start_time: u64,
        end_time: u64,
    ) -> Result<Vec<super::types::Candle>> {
        let req = InfoRequest::CandleSnapshot {
            req: super::types::CandleSnapshotRequest {
                coin: coin.into(),
                interval,
                start_time,
                end_time,
            },
        };
        self.send_info_request("candle_snapshot", &req).await
    }

    /// Retrieves spot token balances for a user.
    ///
    /// Returns all tokens the user holds on the spot market, including held (locked) and total amounts.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    /// use hypersdk::Address;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let user: Address = "0x...".parse()?;
    /// let balances = client.user_balances(user).await?;
    ///
    /// for balance in balances {
    ///     println!("{}: total={}, held={}", balance.coin, balance.total, balance.hold);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn user_balances(&self, user: Address) -> Result<Vec<UserBalance>> {
        #[derive(Deserialize)]
        struct Balances {
            balances: Vec<UserBalance>,
        }

        let req = InfoRequest::SpotClearinghouseState { user };
        let data: Balances = self.send_info_request("user_balances", &req).await?;
        Ok(data.balances)
    }

    /// Retrieves user-specific fee rates.
    ///
    /// Returns effective maker/taker rates for perps and spot, referral discount,
    /// daily volume, and staking discount information.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    /// use hypersdk::Address;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let user: Address = "0x...".parse()?;
    /// let fees = client.user_fees(user).await?;
    ///
    /// println!("maker={} taker={} referral_discount={}",
    ///     fees.maker_rate,
    ///     fees.taker_rate,
    ///     fees.active_referral_discount
    /// );
    /// # Ok(())
    /// # }
    /// ```
    pub async fn user_fees(&self, user: Address) -> Result<UserFees> {
        let req = InfoRequest::UserFees { user };
        self.send_info_request("user_fees", &req).await
    }

    /// Retrieves the clearinghouse state for a user's perpetual positions.
    ///
    /// Returns the complete state of a user's perpetual trading account, including
    /// margin summaries, withdrawable amounts, and all open positions.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    /// use hypersdk::Address;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let user: Address = "0x...".parse()?;
    /// let state = client.clearinghouse_state(user, None).await?;
    ///
    /// // Check account value and withdrawable amount
    /// println!("Account value: {}", state.margin_summary.account_value);
    /// println!("Withdrawable: {}", state.withdrawable);
    ///
    /// // Check margin utilization
    /// let utilization = state.margin_summary.margin_utilization();
    /// println!("Margin utilization: {}%", utilization);
    ///
    /// // Iterate through positions
    /// for asset_position in &state.asset_positions {
    ///     let pos = &asset_position.position;
    ///     println!("{} {}: {} @ {:?} (PnL: {})",
    ///         pos.side(),
    ///         pos.coin,
    ///         pos.szi,
    ///         pos.entry_px,
    ///         pos.unrealized_pnl
    ///     );
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn clearinghouse_state(
        &self,
        user: Address,
        dex_name: Option<String>,
    ) -> Result<ClearinghouseState> {
        let req = InfoRequest::ClearinghouseState {
            user,
            dex: dex_name,
        };
        self.send_info_request("clearinghouse_state", &req).await
    }

    /// Retrieves historical funding rates for a perpetual market.
    ///
    /// Returns funding rate snapshots for the specified coin within the given time range.
    /// Hyperliquid pays funding every hour.
    ///
    /// # Parameters
    ///
    /// - `coin`: Market symbol (e.g., "BTC", "ETH")
    /// - `start_time`: Start time in milliseconds (inclusive)
    /// - `end_time`: Optional end time in milliseconds (inclusive). Defaults to current time.
    ///
    /// # Notes
    ///
    /// - Only the most recent 500 records are returned per request
    /// - To paginate, use the last returned timestamp as the next `start_time`
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    ///
    /// // Get BTC funding rates from the last 24 hours
    /// let end_time = chrono::Utc::now().timestamp_millis() as u64;
    /// let start_time = end_time - 24 * 60 * 60 * 1000; // 24 hours ago
    ///
    /// let rates = client.funding_history("BTC", start_time, Some(end_time)).await?;
    ///
    /// for rate in rates {
    ///     println!("Funding rate at {}: {} (premium: {})",
    ///         rate.time, rate.funding_rate, rate.premium);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn funding_history(
        &self,
        coin: impl Into<String>,
        start_time: u64,
        end_time: Option<u64>,
    ) -> Result<Vec<FundingRate>> {
        let req = InfoRequest::FundingHistory {
            coin: coin.into(),
            start_time,
            end_time,
        };
        self.send_info_request("funding_history", &req).await
    }

    /// Retrieves the multi-signature wallet configuration for a user.
    ///
    /// Returns the list of authorized signers and the signature threshold required
    /// for executing transactions on behalf of a multisig account, or `None` when the
    /// account is not a multisig. The exchange answers `null` for those.
    ///
    /// # Arguments
    ///
    /// * `user` - The address of the multisig account to query
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let multisig_addr = "0x1234567890abcdef1234567890abcdef12345678".parse()?;
    ///
    /// // Get multisig configuration
    /// let Some(config) = client.multi_sig_config(multisig_addr).await? else {
    ///     println!("Not a multisig account");
    ///     return Ok(());
    /// };
    ///
    /// println!("Multisig requires {} of {} signatures",
    ///     config.threshold,
    ///     config.authorized_users.len()
    /// );
    ///
    /// for (i, signer) in config.authorized_users.iter().enumerate() {
    ///     println!("Authorized signer {}: {:?}", i + 1, signer);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn multi_sig_config(&self, user: Address) -> Result<Option<MultiSigConfig>> {
        let req = InfoRequest::UserToMultiSigSigners { user };
        self.send_info_request("multi_sig_config", &req).await
    }

    /// Get API agents for a user.
    ///
    /// Returns a list of additional agents authorized to act on behalf of the specified user.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    /// use alloy::primitives::address;
    /// async fn example() -> anyhow::Result<()> {
    ///     let client = hypercore::mainnet();
    ///     let user = address!("0000000000000000000000000000000000000000");
    ///     let agents = client.api_agents(user).await?;
    ///
    ///     for agent in agents {
    ///         println!("Agent {}: {:?}, valid until: {:?}", agent.name, agent.address, agent.valid_until);
    ///     }
    ///
    ///     Ok(())
    /// }
    /// ```
    pub async fn api_agents(&self, user: Address) -> Result<Vec<ApiAgent>> {
        let req = InfoRequest::ExtraAgents { user };
        self.send_info_request("api_agents", &req).await
    }

    /// Retrieve details for a vault.
    ///
    /// Returns comprehensive information about a vault including performance metrics,
    /// follower information, and configuration.
    ///
    /// # Parameters
    ///
    /// - `vault_address`: The address of the vault to query
    /// - `user`: Optional user address to include follower state for that user
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    /// use hypersdk::Address;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let vault: Address = "0xdfc24b077bc1425ad1dea75bcb6f8158e10df303".parse()?;
    ///
    /// // Get vault details without user-specific follower state
    /// let details = client.vault_details(vault, None).await?;
    /// println!("Vault: {} (APR: {}%)", details.name, details.apr);
    ///
    /// // Get vault details with user-specific follower state
    /// let user: Address = "0x...".parse()?;
    /// let details_with_state = client.vault_details(vault, Some(user)).await?;
    /// if let Some(state) = details_with_state.follower_state {
    ///     println!("Your equity: {}", state.vault_equity);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/info-endpoint#retrieve-details-for-a-vault>
    pub async fn vault_details(
        &self,
        vault_address: Address,
        user: Option<Address>,
    ) -> Result<VaultDetails> {
        let req = InfoRequest::VaultDetails {
            vault_address,
            user,
        };
        self.send_info_request("vault_details", &req).await
    }

    /// Retrieve a user's vault deposits.
    ///
    /// Returns all vaults that a user has deposited into, along with their
    /// current equity in each vault.
    ///
    /// # Parameters
    ///
    /// - `user`: The address of the user to query vault deposits for
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    /// use hypersdk::Address;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let user: Address = "0x...".parse()?;
    ///
    /// let equities = client.user_vault_equities(user).await?;
    /// for equity in equities {
    ///     println!("Vault {:?}: equity = {}", equity.vault_address, equity.equity);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/info-endpoint#retrieve-a-users-vault-deposits>
    pub async fn user_vault_equities(&self, user: Address) -> Result<Vec<UserVaultEquity>> {
        let req = InfoRequest::UserVaultEquities { user };
        self.send_info_request("user_vault_equities", &req).await
    }

    /// Query a user's role.
    ///
    /// Returns the role of an address in the Hyperliquid system. This can be used
    /// to determine if an address is a regular user, vault, agent, or subaccount.
    ///
    /// # Parameters
    ///
    /// - `user`: The address to query the role for
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    /// use hypersdk::Address;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let addr: Address = "0x...".parse()?;
    ///
    /// let role = client.user_role(addr).await?;
    /// match role {
    ///     hypersdk::hypercore::types::UserRole::User => println!("Regular user"),
    ///     hypersdk::hypercore::types::UserRole::Vault => println!("Vault account"),
    ///     hypersdk::hypercore::types::UserRole::Agent { user } => {
    ///         println!("Agent wallet for {}", user);
    ///     }
    ///     hypersdk::hypercore::types::UserRole::SubAccount { master } => println!("Subaccount {master}"),
    ///     hypersdk::hypercore::types::UserRole::Missing => println!("Not found"),
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/info-endpoint#query-a-users-role>
    pub async fn user_role(&self, user: Address) -> Result<UserRole> {
        let req = InfoRequest::UserRole { user };
        self.send_info_request("user_role", &req).await
    }

    /// Retrieve a user's subaccounts.
    ///
    /// Returns all subaccounts associated with a master account, including their
    /// clearinghouse state (perpetuals) and spot balances.
    ///
    /// # Parameters
    ///
    /// - `user`: The address of the master account
    ///
    /// # Notes
    ///
    /// Subaccounts do not have private keys. To perform actions on behalf of a
    /// subaccount, signing should be done by the master account with the
    /// `vault_address` parameter set to the subaccount's address.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    /// use hypersdk::Address;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let master: Address = "0x...".parse()?;
    ///
    /// let subaccounts = client.subaccounts(master).await?;
    /// for sub in subaccounts {
    ///     println!("Subaccount '{}': {:?}", sub.name, sub.sub_account_user);
    ///     println!("  Account value: {}", sub.clearinghouse_state.margin_summary.account_value);
    ///     println!("  Withdrawable: {}", sub.clearinghouse_state.withdrawable);
    ///
    ///     // Check spot balances
    ///     for balance in &sub.spot_state.balances {
    ///         println!("  {}: {}", balance.coin, balance.total);
    ///     }
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/info-endpoint#retrieve-a-users-subaccounts>
    pub async fn subaccounts(&self, user: Address) -> Result<Vec<SubAccount>> {
        let req = InfoRequest::SubAccounts { user };
        // The exchange answers `null`, not `[]`, for a user with no subaccounts.
        let subaccounts: Option<Vec<SubAccount>> =
            self.send_info_request("subaccounts", &req).await?;
        Ok(subaccounts.unwrap_or_default())
    }

    /// Place a gossip priority bid (Dutch auction for read priority).
    ///
    /// This is a **signed action** sent to `/exchange`. Fees are deducted from your
    /// spot HYPE balance and burned. Lower `slot_id` = higher priority (~10ms faster
    /// per slot). There are 5 slots (0–4), each running a Dutch auction on a
    /// synchronized 3-minute schedule.
    ///
    /// `max_gas` is in **wei of HYPE** — 1 HYPE = 1e18 wei. Example: `50 HYPE`
    /// = `U256::from(50u128) * U256::from(1e18)`.
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/priority-fees>
    #[allow(clippy::too_many_arguments)]
    pub async fn gossip_priority_bid<S: SignerSync>(
        &self,
        signer: &S,
        slot_id: u8,
        ip: impl Into<String>,
        max_gas: u64,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<Response> {
        let action = GossipPriorityBid {
            slot_id,
            ip: ip.into(),
            max_gas,
        };
        self.sign_and_send_sync(signer, action, nonce, vault_address, expires_after)
            .await
    }

    /// Query the current gossip priority auction status.
    ///
    /// Returns winning prices, time remaining, and winners for all 5 slots.
    /// Use this to decide how much to bid before calling [`Self::gossip_priority_bid`].
    ///
    /// This is an unsigned info request sent to `/info`.
    pub async fn gossip_priority_auction_status(&self) -> Result<GossipPriorityAuctionStatus> {
        let req = InfoRequest::GossipPriorityAuctionStatus;
        self.send_info_request("gossip_priority_auction_status", &req)
            .await
    }

    /// Schedules a cancellation of all open orders at a specified time.
    ///
    /// This is a signed action that tells the exchange to cancel all of the user's
    /// open orders at the given timestamp. Useful for risk management — for example,
    /// scheduling an end-of-day order sweep.
    ///
    /// # Parameters
    ///
    /// - `signer`: The wallet signing the schedule action
    /// - `nonce`: Unique nonce for this request
    /// - `when`: The UTC time at which all open orders should be canceled
    /// - `vault_address`: Optional vault/subaccount address
    /// - `expires_after`: Optional expiration time for the request itself
    pub async fn schedule_cancel<S: SignerSync>(
        &self,
        signer: &S,
        nonce: u64,
        when: DateTime<Utc>,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        self.sign_and_send_sync(
            signer,
            ScheduleCancel {
                time: Some(when.timestamp_millis() as u64),
            },
            nonce,
            vault_address,
            expires_after,
        )
        .await?
        .into_default()
    }

    /// Places a batch of orders.
    ///
    /// Submits one or more orders to the exchange. Each order must be signed with your private key.
    ///
    /// # Parameters
    ///
    /// - `signer`: Private key signer for EIP-712 signatures
    /// - `batch`: Batch of orders to place
    /// - `nonce`: Unique nonce (typically current timestamp in milliseconds)
    /// - `vault_address`: Optional vault address if trading on behalf of a vault
    /// - `expires_after`: Optional expiration timestamp for the request
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore::{self, types::*, PrivateKeySigner};
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let signer: PrivateKeySigner = "your_key".parse()?;
    ///
    /// // Example order placement - requires dec!() macro and timestamp
    /// // let order = BatchOrder { ... };
    /// // let nonce = chrono::Utc::now().timestamp_millis() as u64;
    /// // let statuses = client.place(&signer, order, nonce, None, None).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn place<S: SignerSync>(
        &self,
        signer: &S,
        batch: BatchOrder,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> impl Future<Output = Result<Vec<OrderResponseStatus>, ActionError<Cloid>>> + Send + 'static
    {
        let cloids: Vec<_> = batch.orders.iter().map(|req| req.cloid).collect();

        let future = self.sign_and_send_sync(signer, batch, nonce, vault_address, expires_after);
        async move { order_statuses(future.await, cloids, placed) }
    }

    /// Place a market buy or sell order for any tradeable market.
    ///
    /// Uses Hyperliquid's native [`TimeInForce::FrontendMarket`] order type, which
    /// fills immediately up to the provided worst acceptable limit price.
    ///
    /// # Parameters
    ///
    /// - `signer`: Private key signer for EIP-712 signatures
    /// - `market`: Market to trade on — pass a [`PerpMarket`], [`SpotMarket`], or [`OutcomeMarket`]
    /// - `is_buy`: `true` for buy, `false` for sell
    /// - `limit_px`: Worst acceptable execution price. Round it to the market tick before calling.
    /// - `size`: Position size in base asset units
    /// - `nonce`: Unique nonce (typically current timestamp in milliseconds)
    /// - `vault_address`: Optional vault address if trading on behalf of a vault
    /// - `expires_after`: Optional expiration timestamp for the request
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore::{self, NonceHandler};
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::testnet();
    /// let signer: hypercore::PrivateKeySigner = "your_key".parse()?;
    /// let nonce_handler = NonceHandler::default();
    ///
    /// // Find ETH perpetual market
    /// let perps = client.perps().await?;
    /// let eth = perps.iter().find(|m| m.name == "ETH").expect("ETH");
    ///
    /// // Market buy 0.01 ETH, accepting fills up to 3500 USDC
    /// let statuses = client
    ///     .market_open(&signer, eth, true, rust_decimal::dec!(3500), rust_decimal::dec!(0.01), nonce_handler.next(), None, None, None)
    ///     .await?;
    ///
    /// for status in &statuses {
    ///     println!("Order result: {:?}", status);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    #[allow(clippy::too_many_arguments)]
    pub async fn market_open<S: SignerSync>(
        &self,
        signer: &S,
        market: impl Market,
        is_buy: bool,
        limit_px: Decimal,
        size: Decimal,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
        builder: Option<Builder>,
    ) -> Result<Vec<OrderResponseStatus>> {
        let batch = BatchOrder {
            orders: vec![OrderRequest {
                asset: market.asset_index(),
                is_buy,
                limit_px,
                sz: size,
                reduce_only: false,
                order_type: OrderTypePlacement::Limit {
                    tif: TimeInForce::FrontendMarket,
                },
                cloid: Default::default(),
            }],
            grouping: OrderGrouping::Na,
            builder,
        };

        Ok(self
            .place(signer, batch, nonce, vault_address, expires_after)
            .await?)
    }

    /// Cancel a batch of orders by exchange-assigned order ID (OID).
    ///
    /// Each cancel request specifies an asset and an order ID. Returns the status
    /// for each cancellation attempt. Errors are wrapped in [`ActionError`] with the
    /// failed OIDs accessible via `.ids()`.
    pub fn cancel<S: SignerSync>(
        &self,
        signer: &S,
        batch: BatchCancel,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> impl Future<Output = Result<Vec<OrderResponseStatus>, ActionError<u64>>> + Send + 'static
    {
        let oids: Vec<_> = batch.cancels.iter().map(|req| req.oid).collect();

        let future = self.sign_and_send_sync(signer, batch, nonce, vault_address, expires_after);
        async move { order_statuses(future.await, oids, canceled) }
    }

    /// Cancel a batch of orders by client-assigned order ID (CLOID).
    ///
    /// Each cancel request specifies an asset and a client order ID. Returns the status
    /// for each cancellation attempt. Errors are wrapped in [`ActionError`] with the
    /// failed CLOIDs accessible via `.ids()`.
    pub fn cancel_by_cloid<S: SignerSync>(
        &self,
        signer: &S,
        batch: BatchCancelCloid,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> impl Future<Output = Result<Vec<OrderResponseStatus>, ActionError<Cloid>>> + Send + 'static
    {
        let cloids: Vec<_> = batch.cancels.iter().map(|req| req.cloid).collect();

        let future = self.sign_and_send_sync(signer, batch, nonce, vault_address, expires_after);
        async move { order_statuses(future.await, cloids, canceled) }
    }

    /// Modify a batch of existing orders (change price, size, or both).
    ///
    /// Each modify request references an order by OID or CLOID and specifies the
    /// new price (`limit_px`) and/or size (`sz`). If only one field is changed, set
    /// the other to its current value. Returns the status for each modification attempt.
    /// Errors are wrapped in [`ActionError`] with the failed order IDs accessible via `.ids()`.
    pub fn modify<S: SignerSync>(
        &self,
        signer: &S,
        batch: BatchModify,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> impl Future<Output = Result<Vec<OrderResponseStatus>, ActionError<OidOrCloid>>> + Send + 'static
    {
        let cloids: Vec<_> = batch.modifies.iter().map(|req| req.oid).collect();

        let future = self.sign_and_send_sync(signer, batch, nonce, vault_address, expires_after);
        async move { order_statuses(future.await, cloids, placed) }
    }

    /// Approve a new agent.
    ///
    /// Approves an agent to act on behalf of the signer's account. An account can have:
    /// - 1 unnamed approved wallet
    /// - Up to 3 named agents
    /// - 2 named agents per subaccount
    ///
    /// # Parameters
    ///
    /// - `signer`: The wallet signing the approval
    /// - `agent`: The address of the agent to approve
    /// - `name`: The name for the agent (or empty string for unnamed)
    /// - `nonce`: The nonce for this action
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    /// use alloy::primitives::address;
    /// use alloy::signers::local::PrivateKeySigner;
    ///
    /// async fn example() -> anyhow::Result<()> {
    ///     let client = hypercore::mainnet();
    ///     let signer = PrivateKeySigner::random();
    ///     let agent = address!("0x97271b6b7f3b23a2f4700ae671b05515ae5c3319");
    ///     let name = "my_agent".to_string();
    ///     let nonce = 123456789;
    ///
    ///     client.approve_agent(&signer, agent, name, nonce).await?;
    ///     Ok(())
    /// }
    /// ```
    pub async fn approve_agent<S: Signer + Send + Sync>(
        &self,
        signer: &S,
        agent: Address,
        name: String,
        nonce: u64,
    ) -> Result<()> {
        let signature_chain_id = self.chain.arbitrum_id().to_owned();

        let approve_agent = ApproveAgent {
            signature_chain_id,
            hyperliquid_chain: self.chain,
            agent_address: agent,
            agent_name: if name.is_empty() { None } else { Some(name) },
            nonce,
        };

        self.sign_and_send(signer, approve_agent, nonce, None, None)
            .await?
            .into_default()
    }

    /// Approve the maximum fee rate a builder can charge for routed orders.
    ///
    /// # Parameters
    ///
    /// - `signer`: The wallet signing the approval
    /// - `builder`: Builder address
    /// - `max_fee_rate`: Max fee as percent string (e.g. `"0.001%"`)
    /// - `nonce`: The nonce for this action
    pub async fn approve_builder_fee<S: Signer + Send + Sync>(
        &self,
        signer: &S,
        builder: Address,
        max_fee_rate: String,
        nonce: u64,
    ) -> Result<()> {
        let approve_builder_fee = ApproveBuilderFee {
            signature_chain_id: self.chain.arbitrum_id().to_owned(),
            hyperliquid_chain: self.chain,
            max_fee_rate,
            builder,
            nonce,
        };

        self.sign_and_send(signer, approve_builder_fee, nonce, None, None)
            .await?
            .into_default()
    }

    /// Convert account to multi-signature user.
    ///
    /// Converts a regular account to a multisig account by specifying authorized signers
    /// and the required signature threshold. After conversion, the account will require
    /// multiple signatures to execute transactions.
    ///
    /// # Parameters
    ///
    /// - `signer`: The wallet signing the conversion (must be the account owner)
    /// - `authorized_users`: List of addresses authorized to sign for the multisig
    /// - `threshold`: Minimum number of signatures required (e.g., 2 for 2-of-3)
    /// - `nonce`: The nonce for this action
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    /// use alloy::primitives::address;
    /// use alloy::signers::local::PrivateKeySigner;
    ///
    /// async fn example() -> anyhow::Result<()> {
    ///     let client = hypercore::mainnet();
    ///     let signer = PrivateKeySigner::random();
    ///     let authorized_users = vec![
    ///         address!("0x1111111111111111111111111111111111111111"),
    ///         address!("0x2222222222222222222222222222222222222222"),
    ///         address!("0x3333333333333333333333333333333333333333"),
    ///     ];
    ///     let threshold = 2; // 2-of-3 multisig
    ///     let nonce = 123456789;
    ///
    ///     client.convert_to_multisig(&signer, authorized_users, threshold, nonce).await?;
    ///
    ///     Ok(())
    /// }
    /// ```
    pub async fn convert_to_multisig<S: Signer + Send + Sync>(
        &self,
        signer: &S,
        authorized_users: Vec<Address>,
        threshold: usize,
        nonce: u64,
    ) -> Result<()> {
        let chain = self.chain;
        let signature_chain_id = chain.arbitrum_id().to_owned();

        let convert = ConvertToMultiSigUser {
            signature_chain_id,
            hyperliquid_chain: chain,
            signers: SignersConfig {
                authorized_users,
                threshold,
            },
            nonce,
        };

        self.sign_and_send(signer, convert, nonce, None, None)
            .await?
            .into_default()
    }

    /// Helper function to transfer from spot Core balance to HyperEVM.
    ///
    /// Sends the specified token from the signer's spot balance on HyperCore to their
    /// corresponding address on HyperEVM. The token must have a cross-chain address configured.
    ///
    /// # Parameters
    ///
    /// - `signer`: The wallet signing the transfer
    /// - `token`: The [`SpotToken`] to transfer (must have a cross-chain address)
    /// - `amount`: Amount to transfer
    /// - `nonce`: Unique nonce for this request
    pub async fn transfer_to_evm<S: Send + SignerSync>(
        &self,
        signer: &S,
        token: SpotToken,
        amount: Decimal,
        nonce: u64,
    ) -> Result<()> {
        let destination = token
            .cross_chain_address
            .ok_or_else(|| anyhow!("token {token} doesn't have a cross chain address"))?;

        self.spot_send(
            signer,
            SpotSend {
                destination,
                token: SendToken(token),
                amount,
                time: nonce,
            },
            nonce,
        )
        .await
    }

    /// Helper function to transfer from perpetual balance to spot.
    ///
    /// Moves USDC from the signer's perpetual (perps) balance to their spot balance.
    /// Only USDC is accepted as `token`.
    ///
    /// # Parameters
    ///
    /// - `signer`: The wallet signing the transfer
    /// - `token`: Must be USDC — other tokens return an error
    /// - `amount`: Amount to transfer
    /// - `nonce`: Unique nonce for this request
    pub async fn transfer_to_spot<S: Signer + SignerSync>(
        &self,
        signer: &S,
        token: SpotToken,
        amount: Decimal,
        nonce: u64,
    ) -> Result<()> {
        self.move_usdc(
            signer,
            token,
            amount,
            nonce,
            AssetTarget::Perp,
            AssetTarget::Spot,
        )
        .await
    }

    /// Helper function to transfer from spot to perpetual balance.
    ///
    /// Moves USDC from the signer's spot balance to their perpetual (perps) balance.
    /// Only USDC is accepted as `token`.
    ///
    /// # Parameters
    ///
    /// - `signer`: The wallet signing the transfer
    /// - `token`: Must be USDC — other tokens return an error
    /// - `amount`: Amount to transfer
    /// - `nonce`: Unique nonce for this request
    pub async fn transfer_to_perps<S: Signer + SignerSync>(
        &self,
        signer: &S,
        token: SpotToken,
        amount: Decimal,
        nonce: u64,
    ) -> Result<()> {
        self.move_usdc(
            signer,
            token,
            amount,
            nonce,
            AssetTarget::Spot,
            AssetTarget::Perp,
        )
        .await
    }

    /// Moves USDC between the signer's own perp and spot balances.
    async fn move_usdc<S: Signer + SignerSync>(
        &self,
        signer: &S,
        token: SpotToken,
        amount: Decimal,
        nonce: u64,
        source_dex: AssetTarget,
        destination_dex: AssetTarget,
    ) -> Result<()> {
        if token.name != "USDC" {
            return Err(anyhow!(
                "only USDC is accepted, tried to transfer {}",
                token.name
            ));
        }

        self.send_asset(
            signer,
            SendAsset {
                destination: signer.address(),
                source_dex,
                destination_dex,
                token: SendToken(token),
                from_sub_account: "".into(),
                amount,
                nonce,
            },
            nonce,
        )
        .await
    }

    /// Send USDC from perpetual balance to another address (perp-to-perp transfer).
    ///
    /// This performs a core USDC transfer between perpetual balances. The amount is
    /// deducted from the signer's perps balance and credited to the destination's
    /// perps balance.
    ///
    /// # Parameters
    ///
    /// - `signer`: The wallet signing the transfer
    /// - `send`: A [`UsdSend`] specifying destination, amount, and timestamp
    /// - `nonce`: Unique nonce for this request
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/exchange-endpoint#core-usdc-transfer>
    pub async fn send_usdc<S: SignerSync>(
        &self,
        signer: &S,
        send: UsdSend,
        nonce: u64,
    ) -> Result<()> {
        self.sign_and_send_sync(signer, send.into_action(self.chain), nonce, None, None)
            .await?
            .into_default()
    }

    /// Deposit or withdraw USDC from a vault.
    ///
    /// # Parameters
    ///
    /// - `signer`: The signer for signing the action
    /// - `vault_address`: The vault to deposit into or withdraw from
    /// - `usd`: Amount of USDC (e.g. `dec!(100.5)` for $100.50; converted internally to micro-units)
    /// - `nonce`: Unique nonce (typically current timestamp in milliseconds)
    /// - `is_deposit`: `true` to deposit, `false` to withdraw
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/exchange-endpoint#vault-transfer>
    pub async fn vault_transfer<S: SignerSync>(
        &self,
        signer: &S,
        vault_address: Address,
        usd: Decimal,
        nonce: u64,
        is_deposit: bool,
    ) -> Result<()> {
        let usd_raw = (usd * rust_decimal::Decimal::from(1_000_000))
            .to_u64()
            .ok_or_else(|| anyhow!("vault_transfer: usd amount out of range: {usd}"))?;
        let action = VaultTransfer {
            vault_address,
            is_deposit,
            usd: usd_raw,
        };
        self.sign_and_send_sync(signer, action, nonce, None, None)
            .await?
            .into_default()
    }

    /// Send USDC between spot and DEX/subaccount balances.
    ///
    /// This performs a `SendAsset` action for spot-to-DEX, DEX-to-spot, or subaccount transfers.
    /// The source and destination are determined by the [`SendAsset`] fields.
    ///
    /// # Parameters
    ///
    /// - `signer`: The wallet signing the transfer
    /// - `send`: A [`SendAsset`] specifying source/destination DEX, token, amount, etc.
    /// - `nonce`: Unique nonce for this request
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/exchange-endpoint#send-asset>
    pub fn send_asset<S: SignerSync>(
        &self,
        signer: &S,
        send: SendAsset,
        nonce: u64,
    ) -> impl Future<Output = Result<()>> + Send + 'static {
        let future =
            self.sign_and_send_sync(signer, send.into_action(self.chain), nonce, None, None);

        async move { future.await?.into_default() }
    }

    /// Agent-signed send asset.
    ///
    /// Same purpose as [`send_asset`](Self::send_asset) but signed by an agent
    /// (API wallet) via L1-action signing. The destination must equal the
    /// source address, so this is limited to self-transfers across DEXes, the
    /// spot balance, or between subaccounts of the same master account.
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/exchange-endpoint#agent-send-asset>
    pub fn agent_send_asset<S: SignerSync>(
        &self,
        signer: &S,
        send: AgentSendAsset,
        nonce: u64,
    ) -> impl Future<Output = Result<()>> + Send + 'static {
        let future = self.sign_and_send_sync(signer, send.into_action(), nonce, None, None);

        async move { future.await?.into_default() }
    }

    /// Send a spot token to another address (spot-to-spot transfer).
    ///
    /// Transfers any spot token between accounts. Unlike [`send_usdc`](Self::send_usdc)
    /// which only handles USDC on perpetual balances, this works with any spot token.
    ///
    /// # Parameters
    ///
    /// - `signer`: The wallet signing the transfer
    /// - `send`: A [`SpotSend`] specifying destination, token, and amount
    /// - `nonce`: Unique nonce for this request
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/exchange-endpoint#core-spot-transfer>
    pub fn spot_send<S: SignerSync>(
        &self,
        signer: &S,
        send: SpotSend,
        nonce: u64,
    ) -> impl Future<Output = Result<()>> + Send + 'static {
        let future =
            self.sign_and_send_sync(signer, send.into_action(self.chain), nonce, None, None);

        async move { future.await?.into_default() }
    }

    /// Update leverage for a perpetual asset.
    ///
    /// Sets the leverage and margin mode (cross or isolated) for a specific asset.
    /// This must be called before opening a position to ensure the correct leverage
    /// is applied.
    ///
    /// # Arguments
    ///
    /// * `signer` - The signer for authentication
    /// * `asset` - The asset index (from [`PerpMarket::index`])
    /// * `is_cross` - `true` for cross margin, `false` for isolated margin
    /// * `leverage` - The desired leverage value (e.g., 10 for 10x)
    /// * `nonce` - Unique nonce for this request
    /// * `vault_address` - Optional vault address if trading on behalf of a vault
    /// * `expires_after` - Optional expiry time for the request
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use hypersdk::hypercore::{self, PrivateKeySigner, NonceHandler};
    ///
    /// let client = hypercore::mainnet();
    /// let signer: PrivateKeySigner = "0x...".parse()?;
    /// let nonce_handler = NonceHandler::default();
    ///
    /// // Set BTC (asset 0) to 10x cross margin
    /// client.update_leverage(&signer, 0, true, 10, nonce_handler.next(), None, None).await?;
    /// ```
    #[allow(clippy::too_many_arguments)]
    pub async fn update_leverage<S: SignerSync>(
        &self,
        signer: &S,
        asset: usize,
        is_cross: bool,
        leverage: u32,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        self.sign_and_send_sync(
            signer,
            Action::UpdateLeverage(UpdateLeverage {
                asset,
                is_cross,
                leverage,
            }),
            nonce,
            vault_address,
            expires_after,
        )
        .await?
        .into_default()
    }

    /// Updates isolated margin for a position.
    ///
    /// `ntli` is the margin delta in USD with 6 decimals: positive adds margin, negative removes it.
    pub async fn update_isolated_margin<S: SignerSync>(
        &self,
        signer: &S,
        asset: usize,
        is_buy: bool,
        ntli: i64,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        self.sign_and_send_sync(
            signer,
            Action::UpdateIsolatedMargin(UpdateIsolatedMargin {
                asset,
                is_buy,
                ntli,
            }),
            nonce,
            vault_address,
            expires_after,
        )
        .await?
        .into_default()
    }

    /// Toggle the EVM user "big blocks" setting via signed action.
    ///
    /// Enables or disables big block processing for the user's HyperEVM account.
    ///
    /// # Parameters
    ///
    /// - `signer`: The wallet signing the action
    /// - `toggle`: `true` to enable big blocks, `false` to disable
    /// - `nonce`: Unique nonce for this request
    /// - `vault_address`: Optional vault/subaccount address
    /// - `expires_after`: Optional expiration time for the request
    pub async fn evm_user_modify<S: SignerSync>(
        &self,
        signer: &S,
        toggle: bool,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        self.sign_and_send_sync(
            signer,
            Action::EvmUserModify {
                using_big_blocks: toggle,
            },
            nonce,
            vault_address,
            expires_after,
        )
        .await?
        .into_default()
    }

    /// Invalidate a nonce by sending a no-op action.
    ///
    /// This burns a nonce without performing any state change. Useful for ensuring
    /// monotonically increasing nonces stay in sync when some transactions are skipped
    /// or when you need to advance the nonce past a specific value.
    ///
    /// # Parameters
    ///
    /// - `signer`: The wallet signing the noop
    /// - `nonce`: The nonce to invalidate
    /// - `vault_address`: Optional vault/subaccount address
    /// - `expires_after`: Optional expiration time for the request
    pub async fn noop<S: SignerSync>(
        &self,
        signer: &S,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        self.sign_and_send_sync(signer, Action::Noop, nonce, vault_address, expires_after)
            .await?
            .into_default()
    }

    // -----------------------------------------------------------------
    // Account Abstraction Mode actions
    // -----------------------------------------------------------------

    /// Query the maximum builder fee approved by a user for a specific builder.
    ///
    /// Returns the maximum fee approved by `user` for `builder`,
    /// expressed in tenths of a basis point (e.g. `1` means 0.001%).
    /// Returns `0` if no approval has been granted.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    /// use hypersdk::Address;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let user: Address = "0x...".parse()?;
    /// let builder: Address = "0x...".parse()?;
    /// let max_fee = client.max_builder_fee(user, builder).await?;
    /// println!("Max approved fee: {} (tenths of a bps)", max_fee);
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/info-endpoint#check-builder-fee-approval>
    pub async fn max_builder_fee(&self, user: Address, builder: Address) -> Result<u32> {
        let req = InfoRequest::MaxBuilderFee { user, builder };
        self.send_info_request("max_builder_fee", &req).await
    }

    /// Query the current account abstraction mode for a user.
    ///
    /// Sends an info request to `/info` with type `"abstraction"`.
    /// Returns the current mode as parsed by [`AbstractionMode`].
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let user: hypersdk::Address = "0x...".parse()?;
    /// let mode = client.abstraction_mode(user).await?;
    /// println!("Current mode: {mode}");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/info-endpoint#retrieve-abstraction-mode>
    pub async fn abstraction_mode(&self, user: Address) -> Result<AbstractionMode> {
        let req = InfoRequest::UserAbstraction { user };
        // Response is a plain string like "unifiedAccount" or "disabled"
        let s: String = self
            .send_info_request("user_abstraction_mode", &req)
            .await?;
        AbstractionMode::from_api_str(&s)
            .map_err(|e| anyhow!("failed to parse user abstraction mode: {e}"))
    }

    /// Query whether HIP-3 DEX abstraction is enabled for a user.
    ///
    /// Returns `None` when the user has never set it, which the API reports as `null`.
    /// The endpoint currently returns HTTP 422 on mainnet and testnet.
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/info-endpoint#query-a-users-hip-3-dex-abstraction-state>
    #[deprecated(
        note = "The endpoint currently returns HTTP 422; see abstraction_mode for the account abstraction mode"
    )]
    pub async fn user_dex_abstraction(&self, user: Address) -> Result<Option<bool>> {
        let req = InfoRequest::UserDexAbstraction { user };
        self.send_info_request("user_dex_abstraction", &req).await
    }

    /// Set abstraction mode via agent-signed action (L1/RMP signing).
    ///
    /// Changes the account's abstraction mode to one of:
    /// - [`AbstractionMode::Standard`] (`"i"`): Separate perp/spot balances
    /// - [`AbstractionMode::UnifiedAccount`] (`"u"`): Unified per-asset balance
    /// - [`AbstractionMode::PortfolioMargin`] (`"p"`): Portfolio margin (pre-alpha)
    ///
    /// This uses RMP-based signing (Agent wrapper) — suitable for API wallets / agents.
    ///
    /// # Parameters
    ///
    /// - `signer`: The agent/API wallet signer
    /// - `mode`: The target abstraction mode
    /// - `nonce`: Unique nonce (typically current timestamp in ms)
    /// - `vault_address`: Optional subaccount/vault address
    /// - `expires_after`: Optional expiration time
    ///
    /// # Important Notes
    ///
    /// - Builder code addresses **must** be in Standard mode to accrue builder fees
    /// - Unified Account and Portfolio Margin have a 50k daily action limit
    /// - Standard mode has no action limits
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/exchange-endpoint#set-account-abstraction-mode-agent-signed>
    pub async fn agent_set_abstraction<S: SignerSync>(
        &self,
        signer: &S,
        mode: AbstractionMode,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::AgentSetAbstraction { abstraction: mode };
        self.sign_and_send_sync(signer, action, nonce, vault_address, expires_after)
            .await?
            .into_default()
    }

    /// Set abstraction mode via user-signed action (EIP-712 signing).
    ///
    /// User-signed variant: requires EIP-712 signing with the `HyperliquidSignTransaction` domain.
    /// This is used when the main account owner wants to change their own abstraction mode
    /// directly (not through an API agent).
    ///
    /// # Parameters
    ///
    /// - `signer`: The account owner's signer (must match the `user` address)
    /// - `user`: The user address to set the mode for (lowercase hex)
    /// - `mode`: The target abstraction mode
    /// - `nonce`: Unique nonce (typically current timestamp in ms)
    ///
    /// Note: user-signed actions do not support `vault_address` or `expires_after`.
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/exchange-endpoint#set-account-abstraction-mode-user-signed>
    pub async fn user_set_abstraction<S: Signer + Send + Sync>(
        &self,
        signer: &S,
        user: Address,
        mode: AbstractionMode,
        nonce: u64,
    ) -> Result<()> {
        let signature_chain_id = self.chain.arbitrum_id().to_owned();

        let action = UserSetAbstractionAction {
            signature_chain_id,
            hyperliquid_chain: self.chain,
            user,
            abstraction: mode,
            nonce,
        };

        self.sign_and_send(
            signer,
            Action::UserSetAbstraction(action),
            nonce,
            None,
            None,
        )
        .await?
        .into_default()
    }

    /// Executes a multisig action on Hyperliquid.
    ///
    /// This method allows multiple signers to authorize a single action (such as placing orders,
    /// canceling orders, or transferring funds) from a multisig wallet. All provided signers must
    /// be authorized on the multisig wallet configuration.
    ///
    /// # Parameters
    ///
    /// - `lead`: The lead signer who submits the transaction to the exchange
    /// - `multi_sig_user`: The multisig wallet address that will execute the action
    /// - `signers`: Iterator of all signers whose signatures are required (typically includes the lead)
    /// - `action`: The action to execute (Order, Cancel, Transfer, etc.)
    /// - `nonce`: Unique nonce for this transaction (typically current timestamp in milliseconds)
    ///
    /// # Multisig Process
    ///
    /// 1. The action is hashed with the multisig address and lead signer
    /// 2. Each signer signs the action hash using their private key
    /// 3. All signatures are collected into a multisig payload
    /// 4. The lead signer signs the entire multisig payload
    /// 5. The signed multisig transaction is submitted to the exchange
    /// 6. The exchange verifies all signatures match the multisig wallet's authorized signers
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore::{self, types::*, PrivateKeySigner};
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    ///
    /// // Parse the signers for the multisig wallet
    /// let signer1: PrivateKeySigner = "key1".parse()?;
    /// let signer2: PrivateKeySigner = "key2".parse()?;
    ///
    /// // The multisig wallet address
    /// let multisig_addr: hypersdk::Address = "0x...".parse()?;
    ///
    /// // Execute multisig operations - requires dec!() macro and timestamp
    /// // let nonce = chrono::Utc::now().timestamp_millis() as u64;
    /// // let response = client.multi_sig(&signer1, multisig_addr, nonce)
    /// //     .signer(&signer2)
    /// //     .place(order, None, None)
    /// //     .await?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn multi_sig<'a, S: Signer + Send + Sync>(
        &'a self,
        lead: &'a S,
        multi_sig_user: Address,
        nonce: u64,
    ) -> MultiSig<'a, S> {
        MultiSig {
            lead,
            multi_sig_user,
            signers: VecDeque::new(),
            signatures: VecDeque::new(),
            client: self,
            nonce,
        }
    }

    /// Send a signed action hashing.
    fn sign_and_send_sync<S: SignerSync, A: Into<Action>>(
        &self,
        signer: &S,
        action: A,
        nonce: u64,
        maybe_vault_address: Option<Address>,
        maybe_expires_after: Option<DateTime<Utc>>,
    ) -> impl Future<Output = Result<Response>> + Send + 'static {
        let action: Action = action.into();
        let res = action.sign_sync(
            signer,
            nonce,
            maybe_vault_address,
            maybe_expires_after,
            self.chain,
        );

        let request = self.http_client.post(self.url("/exchange"));
        async move { post_json(request.json(&res?), None).await }
    }

    /// Send a signed action hashing.
    async fn sign_and_send<S: Signer + Send + Sync, A: Into<Action>>(
        &self,
        signer: &S,
        action: A,
        nonce: u64,
        maybe_vault_address: Option<Address>,
        maybe_expires_after: Option<DateTime<Utc>>,
    ) -> Result<Response> {
        let action: Action = action.into();
        let req = action
            .sign(
                signer,
                nonce,
                maybe_vault_address,
                maybe_expires_after,
                self.chain,
            )
            .await?;

        self.send(req).await
    }

    #[doc(hidden)]
    pub async fn send(&self, req: ActionRequest) -> Result<Response> {
        let request = self
            .http_client
            .post(self.url("/exchange"))
            .timeout(Duration::from_secs(5))
            .json(&req);
        post_json(request, None).await
    }

    /// This client's base URL with its path set to `path`.
    fn url(&self, path: &str) -> Url {
        let mut url = self.base_url.clone();
        url.set_path(path);
        url
    }

    /// Returns perp metadata and asset contexts, aligned by index.
    pub async fn meta_and_asset_ctxs(
        &self,
        dex: Option<String>,
    ) -> Result<(PerpMeta, Vec<PerpAssetCtx>)> {
        let req = InfoRequest::MetaAndAssetCtxs { dex };
        self.send_info_request("meta_and_asset_ctxs", &req).await
    }

    /// Returns spot metadata and asset contexts.
    pub async fn spot_meta_and_asset_ctxs(&self) -> Result<(SpotMeta, Vec<WsSpotAssetCtx>)> {
        let req = InfoRequest::SpotMetaAndAssetCtxs;
        self.send_info_request("spot_meta_and_asset_ctxs", &req)
            .await
    }

    /// Returns the user's rate limit usage.
    pub async fn user_rate_limit(&self, user: Address) -> Result<UserRateLimit> {
        let req = InfoRequest::UserRateLimit { user };
        self.send_info_request("user_rate_limit", &req).await
    }

    /// Returns the user's funding history.
    pub async fn user_funding(
        &self,
        user: Address,
        start_time: u64,
        end_time: Option<u64>,
    ) -> Result<Vec<UserFundingEntry>> {
        let req = InfoRequest::UserFunding {
            user,
            start_time,
            end_time,
        };
        self.send_info_request("user_funding", &req).await
    }

    /// Returns the user's non-funding ledger updates.
    pub async fn user_non_funding_ledger_updates(
        &self,
        user: Address,
        start_time: u64,
        end_time: Option<u64>,
    ) -> Result<Vec<LedgerEntry>> {
        let req = InfoRequest::UserNonFundingLedgerUpdates {
            user,
            start_time,
            end_time,
        };
        self.send_info_request("user_non_funding_ledger_updates", &req)
            .await
    }

    /// Returns predicted funding rates for all coins, across every venue the exchange tracks.
    ///
    /// A venue's entry is `None` when the coin is not listed there, which is distinct from a
    /// funding rate of zero. Treating `None` as zero invents a spread against the venues that
    /// did report one.
    pub async fn predicted_fundings(
        &self,
    ) -> Result<Vec<(String, Vec<(String, Option<PredictedFundingVenue>)>)>> {
        let req = InfoRequest::PredictedFundings;
        self.send_info_request("predicted_fundings", &req).await
    }

    /// Returns coins at open interest cap.
    pub async fn perps_at_open_interest_cap(&self, dex: Option<String>) -> Result<Vec<String>> {
        let req = InfoRequest::PerpsAtOpenInterestCap { dex };
        self.send_info_request("perps_at_open_interest_cap", &req)
            .await
    }

    /// Returns perp deploy auction status.
    pub async fn perp_deploy_auction_status(&self) -> Result<DeployAuctionStatus> {
        let req = InfoRequest::PerpDeployAuctionStatus;
        self.send_info_request("perp_deploy_auction_status", &req)
            .await
    }

    /// Returns user leverage and trade-size limits for a specific asset.
    pub async fn active_asset_data(&self, user: Address, coin: String) -> Result<ActiveAssetData> {
        let req = InfoRequest::ActiveAssetData { user, coin };
        self.send_info_request("active_asset_data", &req).await
    }

    /// Returns OI caps and transfer limits for a HIP-3 DEX.
    pub async fn perp_dex_limits(&self, dex: String) -> Result<PerpDexLimits> {
        let req = InfoRequest::PerpDexLimits { dex };
        self.send_info_request("perp_dex_limits", &req).await
    }

    /// Returns total net deposit for a HIP-3 DEX.
    pub async fn perp_dex_status(&self, dex: String) -> Result<PerpDexStatus> {
        let req = InfoRequest::PerpDexStatus { dex };
        self.send_info_request("perp_dex_status", &req).await
    }

    /// Returns the configuration of every HIP-3 DEX: deployer, oracle updater, fee recipient,
    /// sub-deployer permissions, OI caps, and funding settings.
    ///
    /// Same `perpDexs` request as [`Self::perp_dexes`], which keeps only names and indices.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hypercore;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// for dex in client.perp_dex_details().await? {
    ///     println!("{} oracle signers: {:?}", dex.name, dex.sub_deployers_for("setOracle"));
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn perp_dex_details(&self) -> Result<Vec<PerpDexDetails>> {
        let dexes = self
            .send_info_request("perp_dex_details", &InfoRequest::PerpDexs)
            .await?;
        Ok(PerpDexDetails::from_response(dexes))
    }

    /// Returns a user's approval state on every HIP-3\* venue that has approved them. Venues
    /// that have since removed the approval are listed with no flags.
    ///
    /// HIP-3\* venues are testnet-only.
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/hip-3-deployer-actions#reading-state>
    pub async fn user_star_state(&self, user: Address) -> Result<UserStarState> {
        let req = InfoRequest::UserStarState { user };
        // The exchange answers `null`, not an empty state, for a user no venue has approved.
        let state: Option<UserStarState> = self.send_info_request("user_star_state", &req).await?;
        Ok(state.unwrap_or_default())
    }

    /// Returns the metadata of every perp dex, the default dex first.
    pub async fn all_perp_metas(&self) -> Result<Vec<PerpMeta>> {
        let req = InfoRequest::AllPerpMetas;
        self.send_info_request("all_perp_metas", &req).await
    }

    /// Returns category and description for a coin, or `None` if it has none.
    pub async fn perp_annotation(&self, coin: String) -> Result<Option<PerpAnnotation>> {
        let req = InfoRequest::PerpAnnotation { coin };
        self.send_info_request("perp_annotation", &req).await
    }

    /// Returns all coin categories.
    pub async fn perp_categories(&self) -> Result<Vec<(String, String)>> {
        let req = InfoRequest::PerpCategories;
        self.send_info_request("perp_categories", &req).await
    }

    /// Returns concise coin annotations.
    pub async fn perp_concise_annotations(&self) -> Result<Vec<(String, PerpConciseAnnotation)>> {
        let req = InfoRequest::PerpConciseAnnotations;
        self.send_info_request("perp_concise_annotations", &req)
            .await
    }

    /// Returns spot token deploy state for a user.
    pub async fn spot_deploy_state(&self, user: Address) -> Result<SpotDeployState> {
        let req = InfoRequest::SpotDeployState { user };
        self.send_info_request("spot_deploy_state", &req).await
    }

    /// Returns spot pair deploy auction status.
    pub async fn spot_pair_deploy_auction_status(&self) -> Result<DeployAuctionStatus> {
        let req = InfoRequest::SpotPairDeployAuctionStatus;
        self.send_info_request("spot_pair_deploy_auction_status", &req)
            .await
    }

    /// Returns detailed token info by tokenId.
    pub async fn token_details(&self, token_id: String) -> Result<TokenDetails> {
        let req = InfoRequest::TokenDetails { token_id };
        self.send_info_request("token_details", &req).await
    }

    /// Returns how a HIP-4 outcome settled, or `None` if it has not settled. The exchange
    /// answers `null` both for an outcome that is still trading and for an unknown ID.
    pub async fn settled_outcome(&self, outcome: u64) -> Result<Option<SettledOutcome>> {
        let req = InfoRequest::SettledOutcome { outcome };
        self.send_info_request("settled_outcome", &req).await
    }

    /// Returns user portfolio performance by period: `"day"`, `"week"`, `"month"`,
    /// `"allTime"`, and the same four prefixed with `perp` for the perp side alone.
    pub async fn portfolio(&self, user: Address) -> Result<Vec<(String, VaultPortfolio)>> {
        let req = InfoRequest::Portfolio { user };
        self.send_info_request("portfolio", &req).await
    }

    /// Returns referral state and rewards.
    pub async fn referral(&self, user: Address) -> Result<Referral> {
        let req = InfoRequest::Referral { user };
        self.send_info_request("referral", &req).await
    }

    /// Returns list of approved builder addresses.
    pub async fn approved_builders(&self, user: Address) -> Result<Vec<Address>> {
        let req = InfoRequest::ApprovedBuilders { user };
        self.send_info_request("approved_builders", &req).await
    }

    /// Returns user's staking delegations.
    pub async fn delegations(&self, user: Address) -> Result<Vec<Delegation>> {
        let req = InfoRequest::Delegations { user };
        self.send_info_request("delegations", &req).await
    }

    /// Returns delegation summary for a user.
    pub async fn delegator_summary(&self, user: Address) -> Result<DelegatorSummary> {
        let req = InfoRequest::DelegatorSummary { user };
        self.send_info_request("delegator_summary", &req).await
    }

    /// Returns delegation history for a user.
    pub async fn delegator_history(&self, user: Address) -> Result<Vec<DelegatorEvent>> {
        let req = InfoRequest::DelegatorHistory { user };
        self.send_info_request("delegator_history", &req).await
    }

    /// Returns delegation rewards for a user.
    pub async fn delegator_rewards(&self, user: Address) -> Result<Vec<DelegatorReward>> {
        let req = InfoRequest::DelegatorRewards { user };
        self.send_info_request("delegator_rewards", &req).await
    }

    /// Returns borrow/lend user state.
    pub async fn borrow_lend_user_state(&self, user: Address) -> Result<BorrowLendUserState> {
        let req = InfoRequest::BorrowLendUserState { user };
        self.send_info_request("borrow_lend_user_state", &req).await
    }

    /// Returns borrow/lend reserve state for a specific token.
    pub async fn borrow_lend_reserve_state(&self, token: u32) -> Result<BorrowLendReserveState> {
        let req = InfoRequest::BorrowLendReserveState { token };
        self.send_info_request("borrow_lend_reserve_state", &req)
            .await
    }

    /// Returns all borrow/lend reserve states.
    pub async fn all_borrow_lend_reserve_states(
        &self,
    ) -> Result<Vec<(u32, BorrowLendReserveState)>> {
        let req = InfoRequest::AllBorrowLendReserveStates;
        self.send_info_request("all_borrow_lend_reserve_states", &req)
            .await
    }

    /// Returns all HIP-4 outcome templates.
    ///
    /// Templates are voted on by validators and fix the display text, side names, and typed
    /// keywords that outcome deployments are built from.
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/hip-4-deployer-actions#read-api>
    pub async fn outcome_templates(&self) -> Result<Vec<OutcomeTemplate>> {
        let req = InfoRequest::OutcomeTemplates;
        self.send_info_request("outcome_templates", &req).await
    }

    /// Returns TWAP slice fills for a user via info endpoint.
    pub async fn user_twap_slice_fills(&self, user: Address) -> Result<Vec<TwapSliceFill>> {
        let req = InfoRequest::UserTwapSliceFills { user };
        self.send_info_request("user_twap_slice_fills", &req).await
    }

    /// Returns L2 order book snapshot.
    pub async fn l2_book(
        &self,
        coin: String,
        n_sig_figs: Option<u8>,
        mantissa: Option<u8>,
    ) -> Result<L2Book> {
        let req = InfoRequest::L2Book {
            coin,
            n_sig_figs,
            mantissa,
        };
        self.send_info_request("l2_book", &req).await
    }

    /// Returns simple open orders for a user.
    pub async fn simple_open_orders(&self, user: Address) -> Result<Vec<SimpleOpenOrder>> {
        let req = InfoRequest::OpenOrders { user };
        self.send_info_request("simple_open_orders", &req).await
    }

    // --- Undocumented info requests ---
    //
    // None of these appear in the gitbook, but mainnet answers all of them. Where the
    // response shape is stable it is modelled; the rest return raw JSON.

    /// Returns exchange-wide status flags and server time.
    pub async fn exchange_status(&self) -> Result<ExchangeStatus> {
        self.send_info_request("exchange_status", &InfoRequest::ExchangeStatus)
            .await
    }

    /// Returns the IP addresses of the gossip root nodes.
    pub async fn gossip_root_ips(&self) -> Result<Vec<String>> {
        self.send_info_request("gossip_root_ips", &InfoRequest::GossipRootIps)
            .await
    }

    /// Returns whether the user has VIP fee status.
    pub async fn is_vip(&self, user: Address) -> Result<bool> {
        self.send_info_request("is_vip", &InfoRequest::IsVip { user })
            .await
    }

    /// Returns the vaults the user leads.
    pub async fn leading_vaults(&self, user: Address) -> Result<Vec<LeadingVault>> {
        self.send_info_request("leading_vaults", &InfoRequest::LeadingVaults { user })
            .await
    }

    /// Returns whether the user has accepted terms and may trade.
    pub async fn legal_check(&self, user: Address) -> Result<LegalCheck> {
        self.send_info_request("legal_check", &InfoRequest::LegalCheck { user })
            .await
    }

    /// Returns one margin table by id.
    pub async fn margin_table(&self, id: u32) -> Result<MarginTable> {
        self.send_info_request("margin_table", &InfoRequest::MarginTable { id })
            .await
    }

    /// Returns the maximum market order notional for each leverage bucket,
    /// as `(leverage, max notional)` pairs.
    pub async fn max_market_order_ntls(&self) -> Result<Vec<(u32, Decimal)>> {
        self.send_info_request("max_market_order_ntls", &InfoRequest::MaxMarketOrderNtls)
            .await
    }

    /// Returns the sanction, existence and fee checks for transferring from `source` to `user`.
    pub async fn pre_transfer_check(
        &self,
        user: Address,
        source: Address,
    ) -> Result<PreTransferCheck> {
        let req = InfoRequest::PreTransferCheck { user, source };
        self.send_info_request("pre_transfer_check", &req).await
    }

    /// Returns recent trades for a coin.
    pub async fn recent_trades(&self, coin: String) -> Result<Vec<Trade>> {
        self.send_info_request("recent_trades", &InfoRequest::RecentTrades { coin })
            .await
    }

    /// Returns the user's subaccounts in the newer response shape.
    ///
    /// [`subaccounts`](Self::subaccounts) returns the documented shape.
    pub async fn subaccounts2(&self, user: Address) -> Result<Vec<SubAccountAllDexs>> {
        // The exchange answers `null`, not `[]`, for a user with no subaccounts.
        let subaccounts: Option<Vec<SubAccountAllDexs>> = self
            .send_info_request("subaccounts2", &InfoRequest::SubAccounts2 { user })
            .await?;
        Ok(subaccounts.unwrap_or_default())
    }

    /// Returns the user's TWAP order history.
    pub async fn twap_history(&self, user: Address) -> Result<Vec<TwapHistory>> {
        self.send_info_request("twap_history", &InfoRequest::TwapHistory { user })
            .await
    }

    /// Returns which bridge USDC deposits and withdrawals currently route over.
    pub async fn usdc_routing(&self) -> Result<UsdcRouting> {
        self.send_info_request("usdc_routing", &InfoRequest::UsdcRouting)
            .await
    }

    /// Returns the user's accrued borrow/lend interest.
    pub async fn user_borrow_lend_interest(
        &self,
        user: Address,
        start_time: u64,
        end_time: Option<u64>,
    ) -> Result<Vec<BorrowLendInterest>> {
        let req = InfoRequest::UserBorrowLendInterest {
            user,
            start_time,
            end_time,
        };
        self.send_info_request("user_borrow_lend_interest", &req)
            .await
    }

    /// Returns the user's TWAP slice fills within a time range.
    pub async fn user_twap_slice_fills_by_time(
        &self,
        user: Address,
        start_time: u64,
        end_time: Option<u64>,
        aggregate_by_time: Option<bool>,
    ) -> Result<Vec<TwapSliceFill>> {
        let req = InfoRequest::UserTwapSliceFillsByTime {
            user,
            start_time,
            end_time,
            aggregate_by_time,
        };
        self.send_info_request("user_twap_slice_fills_by_time", &req)
            .await
    }

    /// Returns pending validator votes on L1 actions.
    pub async fn validator_l1_votes(&self) -> Result<Vec<ValidatorL1Vote>> {
        self.send_info_request("validator_l1_votes", &InfoRequest::ValidatorL1Votes)
            .await
    }

    /// Returns every validator's stake, commission and uptime.
    pub async fn validator_summaries(&self) -> Result<Vec<ValidatorSummary>> {
        self.send_info_request("validator_summaries", &InfoRequest::ValidatorSummaries)
            .await
    }

    /// Returns every vault's headline stats.
    pub async fn vault_summaries(&self) -> Result<Vec<VaultSummary>> {
        self.send_info_request("vault_summaries", &InfoRequest::VaultSummaries)
            .await
    }

    /// Returns the frontend-style aggregate account snapshot.
    ///
    /// The matching websocket subscription was removed; subscribe to
    /// [`Subscription::WebData3`](crate::hypercore::types::Subscription::WebData3) for a live
    /// feed.
    pub async fn web_data2(&self, user: Address, dex: Option<String>) -> Result<WebData2> {
        self.send_info_request("web_data2", &InfoRequest::WebData2 { user, dex })
            .await
    }

    // --- Exchange actions (Phase 2) ---

    /// Place a TWAP order.
    pub async fn twap_order<S: SignerSync>(
        &self,
        signer: &S,
        params: TwapOrderParams,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<Response> {
        let action = Action::TwapOrder { twap: params };
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        self.send(req).await
    }

    /// Cancel a TWAP order.
    pub async fn twap_cancel<S: SignerSync>(
        &self,
        signer: &S,
        asset: usize,
        twap_id: u64,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<Response> {
        let action = Action::TwapCancel {
            a: asset,
            t: twap_id,
        };
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        self.send(req).await
    }

    /// Place a native trailing stop and return the ID of the order it places.
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/exchange-endpoint#place-a-trailing-stop-order>
    pub async fn trailing_stop<S: SignerSync>(
        &self,
        signer: &S,
        trailing_stop: TrailingStop,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<u64> {
        let action = Action::TrailingStop(trailing_stop);
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        match self.send(req).await? {
            Response::Ok(OkResponse::TrailingStop { oid }) => Ok(oid),
            Response::Err(err) => Err(ApiError(err).into()),
            other => Err(ApiError(format!("unexpected response: {other:?}")).into()),
        }
    }

    /// Withdraw to Arbitrum L1.
    pub async fn withdraw<S: SignerSync>(
        &self,
        signer: &S,
        destination: Address,
        amount: Decimal,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::Withdraw3(Withdraw3Action {
            signature_chain_id: self.chain.arbitrum_id().to_string(),
            hyperliquid_chain: self.chain,
            destination,
            amount,
            time: nonce,
        });
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Transfer between spot and perp balances.
    pub async fn usd_class_transfer<S: SignerSync>(
        &self,
        signer: &S,
        amount: Decimal,
        to_perp: bool,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::UsdClassTransfer(UsdClassTransferAction {
            signature_chain_id: self.chain.arbitrum_id().to_string(),
            hyperliquid_chain: self.chain,
            amount: amount.to_string(),
            to_perp,
            nonce,
        });
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Stake native token (HYPE) from spot into staking (`cDeposit`, user-signed EIP-712).
    pub async fn stake<S: SignerSync>(
        &self,
        signer: &S,
        wei: u64,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::CDeposit(CDepositAction {
            signature_chain_id: self.chain.arbitrum_id().to_owned(),
            hyperliquid_chain: self.chain,
            wei,
            nonce,
        });
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Stake native token (HYPE) from spot into staking (`cDeposit2`, agent-signed L1 action).
    pub async fn stake_agent<S: SignerSync>(
        &self,
        signer: &S,
        wei: u64,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::CDeposit2 { wei };
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Unstake native token (HYPE) from staking into spot (`cWithdraw`, user-signed EIP-712). 7-day queue.
    pub async fn unstake<S: SignerSync>(
        &self,
        signer: &S,
        wei: u64,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::CWithdraw(CWithdrawAction {
            signature_chain_id: self.chain.arbitrum_id().to_owned(),
            hyperliquid_chain: self.chain,
            wei,
            nonce,
        });
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Delegate or undelegate staked tokens to a validator.
    pub async fn token_delegate<S: SignerSync>(
        &self,
        signer: &S,
        validator: Address,
        is_undelegate: bool,
        wei: u64,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::TokenDelegate(TokenDelegateAction {
            signature_chain_id: self.chain.arbitrum_id().to_owned(),
            hyperliquid_chain: self.chain,
            validator,
            is_undelegate,
            wei,
            nonce,
        });
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Reserve rate-limit request capacity.
    ///
    /// `destination` credits the reserved capacity to another account; `None` credits the signer.
    pub async fn reserve_request_weight<S: SignerSync>(
        &self,
        signer: &S,
        weight: u32,
        destination: Option<Address>,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::ReserveRequestWeight {
            weight,
            destination,
        };
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// HIP-3 backstop liquidator transfer.
    pub async fn hip3_liquidator_transfer<S: SignerSync>(
        &self,
        signer: &S,
        dex: String,
        ntl: u64,
        is_deposit: bool,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::Hip3LiquidatorTransfer(Hip3LiquidatorTransferAction {
            dex,
            ntl,
            is_deposit,
        });
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Send a HIP-1/HIP-2 spot deploy action, or a HIP-4 outcome deploy action.
    ///
    /// Deploying a token is the five-step sequence described on [`SpotDeployAction`]. Lists of
    /// tuples must already be sorted, since the signature covers their encoding.
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/deploying-hip-1-and-hip-2-assets>
    pub async fn spot_deploy<S: SignerSync>(
        &self,
        signer: &S,
        action: SpotDeployAction,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::SpotDeploy(action);
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Send a HIP-3 perp DEX deployer action.
    ///
    /// Lists of tuples must already be sorted, since the signature covers their encoding.
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/hip-3-deployer-actions>
    pub async fn perp_deploy<S: SignerSync>(
        &self,
        signer: &S,
        action: PerpDeployAction,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::PerpDeploy(action);
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Send a HIP-4 outcome deployer action for a venue.
    ///
    /// Lists of tuples must already be sorted, since the signature covers their encoding.
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/hip-4-deployer-actions#action-reference>
    pub async fn outcome_deploy<S: SignerSync>(
        &self,
        signer: &S,
        action: OutcomeDeploy,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::OutcomeDeploy(action);
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Activate or permanently retire a HIP-4 outcome deployer.
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/hip-4-deployer-actions#activation>
    pub async fn activate_outcome_deployer<S: SignerSync>(
        &self,
        signer: &S,
        action: ActivateOutcomeDeployer,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::ActivateOutcomeDeployer(action);
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Transfer a token from Core to the EVM with an extra data payload.
    ///
    /// The recipient contract must implement `ICoreReceiveWithData`. `nonce` is written into the
    /// action as well as the request envelope, so both must match.
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/exchange-endpoint#send-to-evm-with-data>
    #[allow(clippy::too_many_arguments)]
    pub async fn send_to_evm_with_data<S: SignerSync>(
        &self,
        signer: &S,
        token: String,
        amount: Decimal,
        source_dex: String,
        destination_recipient: String,
        address_encoding: AddressEncoding,
        destination_chain_id: u32,
        gas_limit: u64,
        data: Bytes,
        nonce: u64,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::SendToEvmWithData(SendToEvmWithDataAction {
            signature_chain_id: self.chain.arbitrum_id().to_string(),
            hyperliquid_chain: self.chain,
            token,
            amount,
            source_dex,
            destination_recipient,
            address_encoding,
            destination_chain_id,
            gas_limit,
            data,
            nonce,
        });
        let req = action.sign_sync(signer, nonce, None, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Add isolated margin to a position until it reaches `leverage`.
    ///
    /// The leverage-targeting counterpart to [`update_isolated_margin`](Self::update_isolated_margin),
    /// which moves a fixed USDC amount instead.
    pub async fn top_up_isolated_only_margin<S: SignerSync>(
        &self,
        signer: &S,
        asset: u32,
        leverage: Decimal,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::TopUpIsolatedOnlyMargin(TopUpIsolatedOnlyMargin { asset, leverage });
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Claim accrued referral and builder rewards.
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/exchange-endpoint#claim-rewards>
    pub async fn claim_rewards<S: SignerSync>(
        &self,
        signer: &S,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let req = Action::ClaimRewards.sign_sync(
            signer,
            nonce,
            vault_address,
            expires_after,
            self.chain,
        )?;
        self.send(req).await?.into_default()
    }

    /// Authorize an AQAv2 role for an aligned quote asset.
    ///
    /// <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/exchange-endpoint#authorize-aqav2-role>
    pub async fn authorize_aqav2_role<S: SignerSync>(
        &self,
        signer: &S,
        token: u32,
        role: Aqav2Role,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::AuthorizeAqav2Role(AuthorizeAqav2Role { token, role });
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Validator vote on the risk-free rate for an aligned quote asset.
    ///
    /// Only meaningful when the signer is a validator.
    pub async fn validator_l1_stream<S: SignerSync>(
        &self,
        signer: &S,
        risk_free_rate: Decimal,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::ValidatorL1Stream(ValidatorL1Stream { risk_free_rate });
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Replace a single resting order.
    ///
    /// [`modify`](Self::modify) is the batch form. See [`ModifyAction::always_place`] for what
    /// the replacement order is restricted to when that flag is `false`.
    pub async fn modify_order<S: SignerSync>(
        &self,
        signer: &S,
        modify: ModifyAction,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<Vec<OrderResponseStatus>> {
        let action = Action::Modify(modify);
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        match self.send(req).await? {
            Response::Ok(OkResponse::Order { statuses }) => Ok(statuses),
            Response::Err(err) => Err(ApiError(err).into()),
            other => Err(ApiError(format!("unexpected response: {other:?}")).into()),
        }
    }

    // --- Undocumented exchange actions ---
    //
    // None of these appear in the gitbook, but mainnet accepts all of them. Shapes are
    // cross-checked against the nktkas TypeScript SDK.

    /// Supply, withdraw, repay or borrow on the borrow/lend markets.
    ///
    /// A `None` amount means the maximum available.
    pub async fn borrow_lend<S: SignerSync>(
        &self,
        signer: &S,
        borrow_lend: BorrowLendAction,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::BorrowLend(borrow_lend);
        let req = action.sign_sync(signer, nonce, vault_address, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Create a sub-account and return its address.
    pub async fn create_sub_account<S: SignerSync>(
        &self,
        signer: &S,
        name: String,
        nonce: u64,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<Address> {
        let action = Action::CreateSubAccount { name };
        let req = action.sign_sync(signer, nonce, None, expires_after, self.chain)?;
        match self.send(req).await? {
            Response::Ok(OkResponse::CreateSubAccount(address)) => Ok(address),
            Response::Err(err) => Err(ApiError(err).into()),
            other => Err(ApiError(format!("unexpected response: {other:?}")).into()),
        }
    }

    /// Rename a sub-account.
    pub async fn sub_account_modify<S: SignerSync>(
        &self,
        signer: &S,
        sub_account_user: Address,
        name: String,
        nonce: u64,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::SubAccountModify(SubAccountModify {
            sub_account_user,
            name,
        });
        let req = action.sign_sync(signer, nonce, None, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Move perp USDC to or from a sub-account. `usd` is in 1e-6 units.
    pub async fn sub_account_transfer<S: SignerSync>(
        &self,
        signer: &S,
        sub_account_user: Address,
        is_deposit: bool,
        usd: u64,
        nonce: u64,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::SubAccountTransfer(SubAccountTransfer {
            sub_account_user,
            is_deposit,
            usd,
        });
        let req = action.sign_sync(signer, nonce, None, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Move a spot token to or from a sub-account.
    ///
    /// `token` is the `NAME:0x...` identifier from `spotMeta`.
    pub async fn sub_account_spot_transfer<S: SignerSync>(
        &self,
        signer: &S,
        transfer: SubAccountSpotTransfer,
        nonce: u64,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::SubAccountSpotTransfer(transfer);
        let req = action.sign_sync(signer, nonce, None, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Create a vault led by the signer and return its address.
    ///
    /// `initial_usd` is in 1e-6 USDC units and must be at least 100 USDC. The action carries
    /// the nonce a second time, which this sets for you.
    pub async fn create_vault<S: SignerSync>(
        &self,
        signer: &S,
        name: String,
        description: String,
        initial_usd: u64,
        nonce: u64,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<Address> {
        let action = Action::CreateVault(CreateVault {
            name,
            description,
            initial_usd,
            nonce,
        });
        let req = action.sign_sync(signer, nonce, None, expires_after, self.chain)?;
        match self.send(req).await? {
            Response::Ok(OkResponse::CreateVault(address)) => Ok(address),
            Response::Err(err) => Err(ApiError(err).into()),
            other => Err(ApiError(format!("unexpected response: {other:?}")).into()),
        }
    }

    /// Change a vault's deposit and withdrawal policy. `None` leaves a setting unchanged.
    pub async fn vault_modify<S: SignerSync>(
        &self,
        signer: &S,
        vault_address: Address,
        allow_deposits: Option<bool>,
        always_close_on_withdraw: Option<bool>,
        nonce: u64,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::VaultModify(VaultModify {
            vault_address,
            allow_deposits,
            always_close_on_withdraw,
        });
        let req = action.sign_sync(signer, nonce, None, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Pay USDC from a vault leader's balance out to depositors.
    ///
    /// `usd` is in 1e-6 units; `0` closes the vault.
    pub async fn vault_distribute<S: SignerSync>(
        &self,
        signer: &S,
        vault_address: Address,
        usd: u64,
        nonce: u64,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::VaultDistribute(VaultDistribute { vault_address, usd });
        let req = action.sign_sync(signer, nonce, None, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Set the display name shown on the leaderboard. An empty string clears it.
    pub async fn set_display_name<S: SignerSync>(
        &self,
        signer: &S,
        display_name: String,
        nonce: u64,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::SetDisplayName { display_name };
        let req = action.sign_sync(signer, nonce, None, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Record the referral code the signer was referred by. Can only be set once.
    pub async fn set_referrer<S: SignerSync>(
        &self,
        signer: &S,
        code: String,
        nonce: u64,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::SetReferrer { code };
        let req = action.sign_sync(signer, nonce, None, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Claim a referral code for the signer to refer others with.
    pub async fn register_referrer<S: SignerSync>(
        &self,
        signer: &S,
        code: String,
        nonce: u64,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::RegisterReferrer { code };
        let req = action.sign_sync(signer, nonce, None, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Opt in or out of automatic dusting of small spot balances.
    pub async fn toggle_spot_dusting<S: SignerSync>(
        &self,
        signer: &S,
        opt_out: bool,
        nonce: u64,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::SpotUser(SpotUserAction {
            toggle_spot_dusting: ToggleSpotDusting { opt_out },
        });
        let req = action.sign_sync(signer, nonce, None, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Link a HyperEVM contract to a HIP-1 token so the token can be traded on the EVM.
    pub async fn finalize_evm_contract<S: SignerSync>(
        &self,
        signer: &S,
        token: u32,
        input: FinalizeEvmContractInput,
        nonce: u64,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::FinalizeEvmContract(FinalizeEvmContract { token, input });
        let req = action.sign_sync(signer, nonce, None, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Jail or unjail the signer's own validator.
    pub async fn c_signer_action<S: SignerSync>(
        &self,
        signer: &S,
        action: CSignerAction,
        nonce: u64,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::CSignerAction(action);
        let req = action.sign_sync(signer, nonce, None, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Register, reconfigure, or deregister the signer's validator.
    pub async fn c_validator_action<S: SignerSync>(
        &self,
        signer: &S,
        action: CValidatorAction,
        nonce: u64,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<()> {
        let action = Action::CValidatorAction(action);
        let req = action.sign_sync(signer, nonce, None, expires_after, self.chain)?;
        self.send(req).await?.into_default()
    }

    /// Link a staking account to a trading account.
    ///
    /// Sent twice: the staking account signs with `is_finalize = false`, then the trading
    /// account signs with `is_finalize = true`. Each signer passes the *other* account as
    /// `user`.
    pub async fn link_staking_user<S: Signer + Send + Sync>(
        &self,
        signer: &S,
        user: Address,
        is_finalize: bool,
        nonce: u64,
    ) -> Result<()> {
        let action = Action::LinkStakingUser(LinkStakingUserAction {
            signature_chain_id: self.chain.arbitrum_id().to_owned(),
            hyperliquid_chain: self.chain,
            user,
            is_finalize,
            nonce,
        });
        self.sign_and_send(signer, action, nonce, None, None)
            .await?
            .into_default()
    }

    /// Remove a trading account's staking link.
    pub async fn staking_link_disable_trading_user<S: Signer + Send + Sync>(
        &self,
        signer: &S,
        trading_user: Address,
        nonce: u64,
    ) -> Result<()> {
        let action = Action::StakingLinkDisableTradingUser(StakingLinkDisableTradingUserAction {
            signature_chain_id: self.chain.arbitrum_id().to_owned(),
            hyperliquid_chain: self.chain,
            trading_user,
            nonce,
        });
        self.sign_and_send(signer, action, nonce, None, None)
            .await?
            .into_default()
    }

    /// Enable or disable portfolio margin for an account.
    pub async fn user_portfolio_margin<S: Signer + Send + Sync>(
        &self,
        signer: &S,
        user: Address,
        enabled: bool,
        nonce: u64,
    ) -> Result<()> {
        let action = Action::UserPortfolioMargin(UserPortfolioMarginAction {
            signature_chain_id: self.chain.arbitrum_id().to_owned(),
            hyperliquid_chain: self.chain,
            user,
            enabled,
            nonce,
        });
        self.sign_and_send(signer, action, nonce, None, None)
            .await?
            .into_default()
    }

    /// Submit a HIP-4 outcome action (`userOutcome`): split, merge, or negate outcome tokens.
    ///
    /// See [`UserOutcomeAction`] for the available operations and their semantics, or use the
    /// convenience methods [`split_outcome`](Self::split_outcome),
    /// [`merge_outcome`](Self::merge_outcome), [`merge_outcome_question`](Self::merge_outcome_question),
    /// and [`negate_outcome`](Self::negate_outcome).
    pub fn user_outcome<S: SignerSync>(
        &self,
        signer: &S,
        action: UserOutcomeAction,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> impl Future<Output = Result<()>> + Send + 'static {
        let future = self.sign_and_send_sync(
            signer,
            Action::UserOutcome(action),
            nonce,
            vault_address,
            expires_after,
        );
        async move { future.await?.into_default() }
    }

    /// Split `amount` of the quote token into one share of each side of `outcome`.
    pub fn split_outcome<S: SignerSync>(
        &self,
        signer: &S,
        outcome: u32,
        amount: Decimal,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> impl Future<Output = Result<()>> + Send + 'static {
        self.user_outcome(
            signer,
            UserOutcomeAction::split(outcome, amount),
            nonce,
            vault_address,
            expires_after,
        )
    }

    /// Merge matching shares of `outcome` back into the quote token.
    ///
    /// `amount = None` merges the maximum available.
    pub fn merge_outcome<S: SignerSync>(
        &self,
        signer: &S,
        outcome: u32,
        amount: Option<Decimal>,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> impl Future<Output = Result<()>> + Send + 'static {
        self.user_outcome(
            signer,
            UserOutcomeAction::merge(outcome, amount),
            nonce,
            vault_address,
            expires_after,
        )
    }

    /// Merge a full set of mutually-exclusive outcomes within `question` back into the quote token.
    ///
    /// `amount = None` merges the maximum available.
    pub fn merge_outcome_question<S: SignerSync>(
        &self,
        signer: &S,
        question: u32,
        amount: Option<Decimal>,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> impl Future<Output = Result<()>> + Send + 'static {
        self.user_outcome(
            signer,
            UserOutcomeAction::merge_question(question, amount),
            nonce,
            vault_address,
            expires_after,
        )
    }

    /// Negate `outcome` within `question`, converting its shares into the complementary basket.
    pub fn negate_outcome<S: SignerSync>(
        &self,
        signer: &S,
        question: u32,
        outcome: u32,
        amount: Decimal,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> impl Future<Output = Result<()>> + Send + 'static {
        self.user_outcome(
            signer,
            UserOutcomeAction::negate(question, outcome, amount),
            nonce,
            vault_address,
            expires_after,
        )
    }
}

/// Decodes a JSON reply from `res`.
///
/// A non-success status becomes an [`HttpError`] carrying the status, headers, body, and parsed
/// `Retry-After` delay. Both HTTP and JSON errors include `label` when provided.
pub(crate) async fn decode_json<R>(res: reqwest::Response, label: Option<&str>) -> Result<R>
where
    R: for<'de> Deserialize<'de>,
{
    let status = res.status();
    if !status.is_success() {
        let headers = res.headers().clone();
        let retry_after = parse_retry_after(&headers);
        let bytes = res.bytes().await?;
        let body = String::from_utf8_lossy(&bytes).into_owned();
        return Err(HttpError {
            label: label.map(str::to_owned),
            status,
            headers,
            body,
            retry_after,
        }
        .into());
    }

    let bytes = res.bytes().await?;
    let text = String::from_utf8_lossy(&bytes);
    serde_json::from_str(&text).with_context(|| match label {
        Some(label) => format!("[{label}] body={text}"),
        None => format!("body={text}"),
    })
}

/// Sends `request` and parses the JSON reply.
async fn post_json<R>(request: reqwest::RequestBuilder, label: Option<&str>) -> Result<R>
where
    R: for<'de> Deserialize<'de>,
{
    let res = request.send().await?;
    decode_json(res, label).await
}

/// Turns the reply to an order, cancel or modify into its per-order statuses.
///
/// `pick` takes the statuses out of the reply kind the action expects and hands any other
/// kind back. Every failure carries `ids`.
fn order_statuses<T>(
    resp: Result<Response>,
    ids: Vec<T>,
    pick: fn(OkResponse) -> Result<Vec<OrderResponseStatus>, OkResponse>,
) -> Result<Vec<OrderResponseStatus>, ActionError<T>> {
    let err = match resp {
        Ok(Response::Ok(ok)) => match pick(ok) {
            Ok(statuses) => return Ok(statuses),
            Err(other) => format!("unexpected response type: {:?}", Response::Ok(other)),
        },
        Ok(Response::Err(err)) => err,
        Err(err) => err.to_string(),
    };
    Err(ActionError { ids, err })
}

/// The statuses of an order or modify reply.
fn placed(ok: OkResponse) -> Result<Vec<OrderResponseStatus>, OkResponse> {
    match ok {
        OkResponse::Order { statuses } => Ok(statuses),
        other => Err(other),
    }
}

/// The statuses of a cancel reply.
fn canceled(ok: OkResponse) -> Result<Vec<OrderResponseStatus>, OkResponse> {
    match ok {
        OkResponse::Cancel { statuses } => Ok(statuses),
        other => Err(other),
    }
}

/// Builder for constructing and executing multisig transactions on Hyperliquid.
///
/// The `MultiSig` struct provides a fluent API for building multisig transactions that require
/// multiple signers to authorize actions. It collects signatures from all required signers and
/// submits the complete multisig transaction to the exchange.
///
/// # Multisig Flow
///
/// 1. Create a `MultiSig` instance via `Client::multi_sig()`
/// 2. Add signers using `signer()` or `signers()`
/// 3. Execute an action (e.g., `place()`, `send_usdc()`)
/// 4. The builder collects signatures from all signers
/// 5. The lead signer submits the transaction
///
/// # Type Parameters
///
/// - `'a`: Lifetime of the client and signer references
/// - `S`: The signer type implementing `SignerSync + Signer`
///
/// # Example
///
/// ```rust,ignore
/// use hypersdk::hypercore::Client;
/// use alloy::signers::local::PrivateKeySigner;
///
/// let client = Client::mainnet();
/// let lead_signer: PrivateKeySigner = "0x...".parse()?;
/// let signer2: PrivateKeySigner = "0x...".parse()?;
/// let signer3: PrivateKeySigner = "0x...".parse()?;
/// let multisig_address = "0x...".parse()?;
/// let nonce = chrono::Utc::now().timestamp_millis() as u64;
///
/// // Execute a multisig order
/// let response = client
///     .multi_sig(&lead_signer, multisig_address, nonce)
///     .signer(&signer2)
///     .signer(&signer3)
///     .place(order, None, None)
///     .await?;
/// ```
///
/// # Notes
///
/// - The lead signer is the one who submits the transaction but also signs it
/// - All signers (including lead) must be authorized on the multisig wallet
/// - The order of signers should match the wallet's configuration
/// - Nonce must be unique for each transaction (typically millisecond timestamp)
pub struct MultiSig<'a, S: Signer + Send + Sync> {
    lead: &'a S,
    multi_sig_user: Address,
    signers: VecDeque<&'a S>,
    signatures: VecDeque<Signature>,
    nonce: u64,
    client: &'a Client,
}

impl<'a, S> MultiSig<'a, S>
where
    S: Signer + Send + Sync,
{
    /// Add a single signer to the multisig transaction.
    ///
    /// This method adds one signer to the list of signers who will authorize the transaction.
    /// You can chain multiple calls to add multiple signers.
    ///
    /// # Parameters
    ///
    /// - `signer`: A reference to the signer to add
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// client
    ///     .multi_sig(&lead, multisig_addr, nonce)
    ///     .signer(&signer1)
    ///     .signer(&signer2)
    ///     .signer(&signer3)
    ///     .place(order, None, None)
    ///     .await?;
    /// ```
    pub fn signer(mut self, signer: &'a S) -> Self {
        self.signers.push_back(signer);
        self
    }

    /// Add multiple signers to the multisig transaction.
    ///
    /// This method adds a collection of signers at once. More convenient than calling
    /// `signer()` multiple times when you have signers in a collection.
    ///
    /// # Parameters
    ///
    /// - `signers`: An iterable collection of signer references
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// let signers = vec![&signer1, &signer2, &signer3];
    ///
    /// client
    ///     .multi_sig(&lead, multisig_addr, nonce)
    ///     .signers(signers)
    ///     .place(order, None, None)
    ///     .await?;
    /// ```
    pub fn signers(mut self, signers: impl IntoIterator<Item = &'a S>) -> Self {
        self.signers.extend(signers);
        self
    }

    /// Append pre-existing signatures to the multisig transaction.
    ///
    /// This method allows you to include signatures that were already collected separately,
    /// rather than generating them from signers. This is useful when:
    /// - Signatures were collected offline or asynchronously
    /// - You're aggregating signatures from multiple sources
    /// - You have a partial multisig that needs additional signatures
    ///
    /// The signatures should be in the same order and format as expected by the multisig
    /// wallet configuration.
    ///
    /// # Parameters
    ///
    /// - `signatures`: An iterable collection of pre-existing signatures
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use hypersdk::hypercore::types::Signature;
    ///
    /// // Signatures collected from external sources
    /// let existing_sigs: Vec<Signature> = vec![
    ///     sig1, sig2, sig3
    /// ];
    ///
    /// client
    ///     .multi_sig(&lead, multisig_addr, nonce)
    ///     .signatures(existing_sigs)
    ///     .signer(&additional_signer)  // Can still add more signers
    ///     .place(order, None, None)
    ///     .await?;
    /// ```
    ///
    /// # Notes
    ///
    /// - Signatures are appended in order to the signature list
    /// - You can mix pre-existing signatures with new signers
    /// - Ensure signatures match the action being signed and the multisig configuration
    /// - The total number of signatures must match the multisig threshold
    pub fn signatures(mut self, signatures: impl IntoIterator<Item = Signature>) -> Self {
        self.signatures.extend(signatures);
        self
    }

    /// Place orders using the multisig account.
    ///
    /// This method collects signatures from all signers for a batch order placement using
    /// RMP (MessagePack) hashing, then submits the multisig transaction to the exchange.
    ///
    /// # Process
    ///
    /// 1. Creates an RMP hash of the order action
    /// 2. Each signer signs the hash using EIP-712
    /// 3. Collects all signatures into a `MultiSigAction`
    /// 4. Lead signer submits the complete transaction
    ///
    /// # Parameters
    ///
    /// - `batch`: The batch order to place
    /// - `vault_address`: Optional vault address if trading on behalf of a vault
    /// - `expires_after`: Optional expiration time for the request
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use hypersdk::hypercore::types::{BatchOrder, OrderRequest, OrderTypePlacement, TimeInForce};
    /// use rust_decimal::dec;
    ///
    /// let order = OrderRequest {
    ///     asset: 0,
    ///     is_buy: true,
    ///     limit_px: dec!(50000),
    ///     sz: dec!(0.1),
    ///     reduce_only: false,
    ///     order_type: OrderTypePlacement::Limit {
    ///         tif: TimeInForce::Gtc,
    ///     },
    ///     cloid: [0u8; 16].into(),
    /// };
    ///
    /// let batch = BatchOrder {
    ///     orders: vec![order],
    ///     grouping: OrderGrouping::Na,
    ///     builder: None,
    /// };
    ///
    /// let statuses = client
    ///     .multi_sig(&lead, multisig_addr, nonce)
    ///     .signers(&signers)
    ///     .place(batch, None, None)
    ///     .await?;
    ///
    /// for status in statuses {
    ///     match status {
    ///         OrderResponseStatus::Resting { oid, .. } => {
    ///             println!("Order {} placed", oid);
    ///         }
    ///         OrderResponseStatus::Error(err) => {
    ///             eprintln!("Order failed: {}", err);
    ///         }
    ///         _ => {}
    ///     }
    /// }
    /// ```
    pub async fn place(
        &self,
        batch: BatchOrder,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<Vec<OrderResponseStatus>, ActionError<Cloid>> {
        let cloids: Vec<_> = batch.orders.iter().map(|req| req.cloid).collect();

        let resp = async {
            let action = self
                .collect(
                    Action::Order(batch),
                    self.nonce,
                    vault_address,
                    expires_after,
                )
                .await?;
            self.client
                .sign_and_send(self.lead, action, self.nonce, vault_address, expires_after)
                .await
        };
        order_statuses(resp.await, cloids, placed)
    }

    /// Send USDC from the multisig account.
    ///
    /// This method collects signatures from all signers for a USDC transfer using EIP-712
    /// typed data, then submits the multisig transaction to the exchange.
    ///
    /// # Process
    ///
    /// 1. Creates EIP-712 typed data from the UsdSend action
    /// 2. Each signer signs the typed data directly using EIP-712
    /// 3. Collects all signatures into a `MultiSigAction`
    /// 4. Lead signer submits the complete transaction
    ///
    /// # Parameters
    ///
    /// - `send`: The UsdSend parameters (destination, amount, time). The chain comes
    ///   from the client, and `send.time` is used as the action nonce.
    ///
    /// Signatures are collected with `send.time` as the nonce, and the transaction is
    /// submitted with the nonce passed to [`multi_sig`](Client::multi_sig), so both
    /// must be the same value.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::Address;
    /// use hypersdk::hypercore::{self, PrivateKeySigner, types::UsdSend};
    /// use rust_decimal::dec;
    ///
    /// # async fn example(
    /// #     lead_signer: PrivateKeySigner,
    /// #     signers: Vec<PrivateKeySigner>,
    /// #     multisig_address: Address,
    /// #     destination: Address,
    /// # ) -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let nonce = chrono::Utc::now().timestamp_millis() as u64;
    ///
    /// let send = UsdSend {
    ///     destination,
    ///     amount: dec!(100),
    ///     time: nonce,
    /// };
    ///
    /// client
    ///     .multi_sig(&lead_signer, multisig_address, nonce)
    ///     .signers(&signers)
    ///     .send_usdc(send)
    ///     .await?;
    ///
    /// println!("Successfully sent 100 USDC from multisig account");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Notes
    ///
    /// - Uses EIP-712 typed data signatures (different from order placement which uses RMP)
    /// - Time should typically be the current timestamp in milliseconds
    /// - Destination can be any valid Ethereum address
    /// - Amount is in USDC (6 decimals on-chain, but use regular decimal representation)
    pub async fn send_usdc(&self, send: UsdSend) -> Result<()> {
        let nonce = send.time;
        self.submit(send.into_action(self.client.chain).into(), nonce)
            .await
    }

    /// Send assets from the multisig account.
    ///
    /// This method collects signatures from all signers for an asset transfer using EIP-712
    /// typed data, then submits the multisig transaction to the exchange. This can be used
    /// to transfer assets between different destinations (accounts, DEXes, subaccounts).
    ///
    /// # Process
    ///
    /// 1. Creates EIP-712 typed data from the SendAsset action
    /// 2. Each signer signs the typed data directly using EIP-712
    /// 3. Collects all signatures into a `MultiSigAction`
    /// 4. Lead signer submits the complete transaction
    ///
    /// # Parameters
    ///
    /// - `send`: The SendAsset parameters (destination, token, amount, source/dest DEX, etc.).
    ///   The chain comes from the client, and `send.nonce` is used as the action nonce.
    ///
    /// Signatures are collected with `send.nonce`, and the transaction is submitted with
    /// the nonce passed to [`multi_sig`](Client::multi_sig), so both must be the same value.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::Address;
    /// use hypersdk::hypercore::{
    ///     self, PrivateKeySigner,
    ///     types::{AssetTarget, SendAsset, SendToken},
    /// };
    /// use rust_decimal::dec;
    ///
    /// # async fn example(
    /// #     lead_signer: PrivateKeySigner,
    /// #     signers: Vec<PrivateKeySigner>,
    /// #     multisig_address: Address,
    /// #     destination: Address,
    /// # ) -> anyhow::Result<()> {
    /// let client = hypercore::mainnet();
    /// let nonce = chrono::Utc::now().timestamp_millis() as u64;
    ///
    /// // Get the token info first
    /// let tokens = client.spot_tokens().await?;
    /// let usdc = tokens.iter().find(|t| t.name == "USDC").unwrap();
    ///
    /// let send = SendAsset {
    ///     destination,
    ///     source_dex: AssetTarget::Perp,      // perp balance
    ///     destination_dex: AssetTarget::Perp, // recipient's perp balance
    ///     token: SendToken(usdc.clone()),
    ///     from_sub_account: String::new(),    // empty for the main account
    ///     amount: dec!(100),
    ///     nonce,
    /// };
    ///
    /// client
    ///     .multi_sig(&lead_signer, multisig_address, nonce)
    ///     .signers(&signers)
    ///     .send_asset(send)
    ///     .await?;
    ///
    /// println!("Successfully sent 100 USDC from multisig account");
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Notes
    ///
    /// - Uses EIP-712 typed data signatures (different from order placement which uses RMP)
    /// - Source/destination DEX can be [`AssetTarget::Perp`], [`AssetTarget::Spot`], or a HIP-3 [`AssetTarget::Dex`]
    /// - Token must be obtained from the `spot_tokens()` API call
    /// - Nonce should be unique for each transaction (typically current timestamp in ms)
    pub async fn send_asset(&self, send: SendAsset) -> Result<()> {
        let nonce = send.nonce;
        self.submit(send.into_action(self.client.chain).into(), nonce)
            .await
    }

    /// Approve a new agent for the multisig account.
    ///
    /// Approves an agent to act on behalf of the multisig account. An account can have:
    /// - 1 unnamed approved wallet
    /// - Up to 3 named agents
    /// - 2 named agents per subaccount
    ///
    /// # Parameters
    ///
    /// - `agent`: The address of the agent to approve
    /// - `name`: The name for the agent (or empty string for unnamed)
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// let agent = address!("0x97271b6b7f3b23a2f4700ae671b05515ae5c3319");
    /// let name = "my_agent".to_string();
    ///
    /// client
    ///     .multi_sig(&lead, multisig_addr, nonce)
    ///     .signer(&signer1)
    ///     .signer(&signer2)
    ///     .approve_agent(agent, name)
    ///     .await?;
    /// ```
    pub async fn approve_agent(&self, agent: Address, name: String) -> Result<()> {
        let chain = self.client.chain;
        let signature_chain_id = chain.arbitrum_id().to_owned();

        let approve_agent = ApproveAgent {
            signature_chain_id,
            hyperliquid_chain: chain,
            agent_address: agent,
            agent_name: if name.is_empty() { None } else { Some(name) },
            nonce: self.nonce,
        };

        self.submit(Action::ApproveAgent(approve_agent), self.nonce)
            .await
    }

    /// Approve the maximum fee rate a builder can charge for routed orders.
    pub async fn approve_builder_fee(&self, builder: Address, max_fee_rate: String) -> Result<()> {
        let chain = self.client.chain;

        let approve_builder_fee = ApproveBuilderFee {
            signature_chain_id: chain.arbitrum_id().to_owned(),
            hyperliquid_chain: chain,
            max_fee_rate,
            builder,
            nonce: self.nonce,
        };

        self.submit(Action::ApproveBuilderFee(approve_builder_fee), self.nonce)
            .await
    }

    /// Convert multisig account back to normal user.
    ///
    /// Converts the multisig account back to a regular single-signer account by setting
    /// the signers to null. After conversion, the account will only require a single
    /// signature to execute transactions.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// client
    ///     .multi_sig(&lead, multisig_addr, nonce)
    ///     .signer(&signer1)
    ///     .signer(&signer2)
    ///     .convert_to_normal_user()
    ///     .await?;
    /// ```
    pub async fn convert_to_normal_user(&self) -> Result<()> {
        let chain = self.client.chain;

        let convert = ConvertToMultiSigUser {
            signature_chain_id: chain.arbitrum_id().to_owned(),
            hyperliquid_chain: chain,
            signers: SignersConfig {
                authorized_users: vec![], // Empty vec serializes to "null"
                threshold: 0,
            },
            nonce: self.nonce,
        };

        self.submit(Action::ConvertToMultiSigUser(convert), self.nonce)
            .await
    }

    /// Collects every signer's signature over `action`, signed with `nonce`.
    async fn collect(
        &self,
        action: Action,
        nonce: u64,
        vault_address: Option<Address>,
        expires_after: Option<DateTime<Utc>>,
    ) -> Result<MultiSigAction> {
        multisig_collect_signatures_with_context(
            self.lead.address(),
            self.multi_sig_user,
            self.signers.iter().copied(),
            self.signatures.iter().copied(),
            action,
            nonce,
            vault_address,
            expires_after,
            self.client.chain,
        )
        .await
    }

    /// Collects signatures over `action` with `nonce`, then has the lead submit it with the
    /// builder's own nonce and expects the default reply.
    async fn submit(&self, action: Action, nonce: u64) -> Result<()> {
        let action = self.collect(action, nonce, None, None).await?;
        self.client
            .sign_and_send(self.lead, action, self.nonce, None, None)
            .await?
            .into_default()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use alloy::{primitives::B128, signers::local::PrivateKeySigner};
    use either::Either;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::*;
    use crate::hypercore::types::{Cancel, CancelByCloid, Modify};

    const BOOM: &str = "boom";
    const NOT_JSON: &str = "not json";
    const REJECTED: &str = r#"{"status":"err","response":"Insufficient margin"}"#;
    const DEFAULT_OK: &str = r#"{"status":"ok","response":{"type":"default"}}"#;
    const ORDER_OK: &str = r#"{"status":"ok","response":{"type":"order","data":{"statuses":[{"resting":{"oid":7}}]}}}"#;
    const CANCEL_OK: &str =
        r#"{"status":"ok","response":{"type":"cancel","data":{"statuses":["success"]}}}"#;

    const HTTP_500: &str = "HTTP 500 Internal Server Error body=boom";
    const UNEXPECTED_ORDER: &str =
        "unexpected response type: Ok(Order { statuses: [Resting { oid: 7, cloid: None }] })";
    const UNEXPECTED_CANCEL: &str = "unexpected response type: Ok(Cancel { statuses: [Success] })";

    /// One request the server received.
    #[derive(Debug, Clone)]
    struct Received {
        path: String,
        body: String,
    }

    impl Received {
        /// The body as the signed exchange request it should be.
        fn action(&self) -> ActionRequest {
            serde_json::from_str(&self.body).unwrap()
        }
    }

    /// A local HTTP server that answers every request with one fixed reply.
    struct Server {
        url: Url,
        received: Arc<Mutex<Vec<Received>>>,
    }

    impl Server {
        async fn start(status: u16, body: &'static str) -> Self {
            Self::start_with(status, &[], body, Duration::ZERO).await
        }

        async fn start_with_headers(
            status: u16,
            headers: &'static [(&'static str, &'static str)],
            body: &'static str,
        ) -> Self {
            Self::start_with(status, headers, body, Duration::ZERO).await
        }

        /// Reads each request in full, waits `delay`, then replies with `status` and `body`.
        async fn start_delayed(status: u16, body: &'static str, delay: Duration) -> Self {
            Self::start_with(status, &[], body, delay).await
        }

        async fn start_with(
            status: u16,
            extra_headers: &'static [(&'static str, &'static str)],
            body: &'static str,
            delay: Duration,
        ) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap())
                .parse()
                .unwrap();
            let received = Arc::new(Mutex::new(Vec::new()));
            let log = received.clone();
            tokio::spawn(async move {
                loop {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let log = log.clone();
                    tokio::spawn(async move {
                        let request = read_request(&mut socket).await;
                        log.lock().unwrap().push(request);
                        tokio::time::sleep(delay).await;
                        let mut header_block = String::new();
                        for (name, value) in extra_headers {
                            header_block.push_str(name);
                            header_block.push_str(": ");
                            header_block.push_str(value);
                            header_block.push_str("\r\n");
                        }
                        let response = format!(
                            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{header_block}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        // The client may have given up already, after a timeout.
                        let _ = socket.write_all(response.as_bytes()).await;
                    });
                }
            });
            Self { url, received }
        }

        fn client(&self) -> Client {
            Client::new(Chain::Mainnet).with_url(self.url.clone())
        }

        /// The only request received so far.
        fn request(&self) -> Received {
            let received = self.received.lock().unwrap();
            assert_eq!(received.len(), 1, "requests: {received:?}");
            received[0].clone()
        }
    }

    async fn read_request(socket: &mut tokio::net::TcpStream) -> Received {
        let mut request = Vec::new();
        let mut chunk = [0; 4096];
        loop {
            let read = socket.read(&mut chunk).await.unwrap();
            assert!(read > 0, "client closed before sending the request");
            request.extend_from_slice(&chunk[..read]);
            let text = String::from_utf8_lossy(&request);
            let Some((head, body)) = text.split_once("\r\n\r\n") else {
                continue;
            };
            let length: usize = head
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .map(|(_, value)| value.trim().parse().unwrap())
                .unwrap();
            if body.len() >= length {
                let path = head.split_whitespace().nth(1).unwrap().to_owned();
                return Received {
                    path,
                    body: body.to_owned(),
                };
            }
        }
    }

    fn signer() -> PrivateKeySigner {
        PrivateKeySigner::random()
    }

    fn cloid(byte: u8) -> Cloid {
        B128::repeat_byte(byte)
    }

    fn order(cloid: Cloid) -> OrderRequest {
        OrderRequest {
            asset: 0,
            is_buy: true,
            limit_px: Decimal::ONE,
            sz: Decimal::ONE,
            reduce_only: false,
            order_type: OrderTypePlacement::Limit {
                tif: TimeInForce::Gtc,
            },
            cloid,
        }
    }

    fn batch_order() -> BatchOrder {
        BatchOrder {
            orders: vec![order(cloid(1)), order(cloid(2))],
            grouping: OrderGrouping::Na,
            builder: None,
        }
    }

    fn batch_cancel() -> BatchCancel {
        BatchCancel {
            cancels: vec![Cancel { asset: 0, oid: 11 }, Cancel { asset: 0, oid: 12 }],
            fast: false,
        }
    }

    fn batch_cancel_cloid() -> BatchCancelCloid {
        BatchCancelCloid {
            cancels: vec![CancelByCloid {
                asset: 0,
                cloid: cloid(3),
            }],
            fast: false,
        }
    }

    fn batch_modify() -> BatchModify {
        BatchModify {
            modifies: vec![
                Modify {
                    oid: Either::Left(21),
                    order: order(cloid(4)),
                },
                Modify {
                    oid: Either::Right(cloid(5)),
                    order: order(cloid(5)),
                },
            ],
            always_place: false,
        }
    }

    fn usdc() -> SpotToken {
        token("USDC")
    }

    fn token(name: &str) -> SpotToken {
        SpotToken {
            name: name.into(),
            index: 0,
            token_id: cloid(9),
            evm_contract: None,
            cross_chain_address: None,
            sz_decimals: 2,
            wei_decimals: 8,
            evm_extra_decimals: 0,
        }
    }

    async fn place(server: &Server) -> Result<Vec<OrderResponseStatus>, ActionError<Cloid>> {
        server
            .client()
            .place(&signer(), batch_order(), 1, None, None)
            .await
    }

    async fn cancel(server: &Server) -> Result<Vec<OrderResponseStatus>, ActionError<u64>> {
        server
            .client()
            .cancel(&signer(), batch_cancel(), 1, None, None)
            .await
    }

    async fn cancel_by_cloid(
        server: &Server,
    ) -> Result<Vec<OrderResponseStatus>, ActionError<Cloid>> {
        server
            .client()
            .cancel_by_cloid(&signer(), batch_cancel_cloid(), 1, None, None)
            .await
    }

    async fn modify(server: &Server) -> Result<Vec<OrderResponseStatus>, ActionError<OidOrCloid>> {
        server
            .client()
            .modify(&signer(), batch_modify(), 1, None, None)
            .await
    }

    async fn multisig_place(
        server: &Server,
    ) -> Result<Vec<OrderResponseStatus>, ActionError<Cloid>> {
        let lead = signer();
        let other = signer();
        server
            .client()
            .multi_sig(&lead, Address::repeat_byte(7), 1)
            .signer(&other)
            .place(batch_order(), None, None)
            .await
    }

    /// The action of the only request received, which must have gone to `/exchange`.
    fn sent_action(server: &Server) -> Action {
        let request = server.request();
        assert_eq!(request.path, "/exchange");
        request.action().action
    }

    #[tokio::test]
    async fn place_reports_each_response_shape() {
        let cloids = vec![cloid(1), cloid(2)];

        let server = Server::start(500, BOOM).await;
        let err = place(&server).await.unwrap_err();
        assert_eq!(err.message(), HTTP_500);
        assert_eq!(err.ids(), cloids);
        assert!(matches!(sent_action(&server), Action::Order(_)));

        let err = place(&Server::start(200, NOT_JSON).await)
            .await
            .unwrap_err();
        assert_eq!(err.message(), "body=not json");

        let err = place(&Server::start(200, REJECTED).await)
            .await
            .unwrap_err();
        assert_eq!(err.message(), "Insufficient margin");
        assert_eq!(err.ids(), cloids);

        let statuses = place(&Server::start(200, ORDER_OK).await).await.unwrap();
        assert_eq!(format!("{statuses:?}"), "[Resting { oid: 7, cloid: None }]");

        let err = place(&Server::start(200, CANCEL_OK).await)
            .await
            .unwrap_err();
        assert_eq!(err.message(), UNEXPECTED_CANCEL);
        assert_eq!(err.ids(), cloids);
    }

    #[tokio::test]
    async fn cancel_reports_each_response_shape() {
        let oids = vec![11, 12];

        let server = Server::start(500, BOOM).await;
        let err = cancel(&server).await.unwrap_err();
        assert_eq!(err.message(), HTTP_500);
        assert_eq!(err.ids(), oids);
        assert!(matches!(sent_action(&server), Action::Cancel(_)));

        let err = cancel(&Server::start(200, REJECTED).await)
            .await
            .unwrap_err();
        assert_eq!(err.message(), "Insufficient margin");
        assert_eq!(err.ids(), oids);

        let statuses = cancel(&Server::start(200, CANCEL_OK).await).await.unwrap();
        assert_eq!(format!("{statuses:?}"), "[Success]");

        let err = cancel(&Server::start(200, ORDER_OK).await)
            .await
            .unwrap_err();
        assert_eq!(err.message(), UNEXPECTED_ORDER);
        assert_eq!(err.ids(), oids);
    }

    #[tokio::test]
    async fn cancel_by_cloid_reports_each_response_shape() {
        let cloids = vec![cloid(3)];

        let server = Server::start(500, BOOM).await;
        let err = cancel_by_cloid(&server).await.unwrap_err();
        assert_eq!(err.message(), HTTP_500);
        assert_eq!(err.ids(), cloids);
        assert!(matches!(sent_action(&server), Action::CancelByCloid(_)));

        let err = cancel_by_cloid(&Server::start(200, REJECTED).await)
            .await
            .unwrap_err();
        assert_eq!(err.message(), "Insufficient margin");

        let statuses = cancel_by_cloid(&Server::start(200, CANCEL_OK).await)
            .await
            .unwrap();
        assert_eq!(format!("{statuses:?}"), "[Success]");

        let err = cancel_by_cloid(&Server::start(200, ORDER_OK).await)
            .await
            .unwrap_err();
        assert_eq!(err.message(), UNEXPECTED_ORDER);
        assert_eq!(err.ids(), cloids);
    }

    #[tokio::test]
    async fn modify_reports_each_response_shape() {
        let ids = vec![Either::Left(21), Either::Right(cloid(5))];

        let server = Server::start(500, BOOM).await;
        let err = modify(&server).await.unwrap_err();
        assert_eq!(err.message(), HTTP_500);
        assert_eq!(err.ids(), ids);
        assert!(matches!(sent_action(&server), Action::BatchModify(_)));

        let err = modify(&Server::start(200, REJECTED).await)
            .await
            .unwrap_err();
        assert_eq!(err.message(), "Insufficient margin");

        let statuses = modify(&Server::start(200, ORDER_OK).await).await.unwrap();
        assert_eq!(format!("{statuses:?}"), "[Resting { oid: 7, cloid: None }]");

        let err = modify(&Server::start(200, CANCEL_OK).await)
            .await
            .unwrap_err();
        assert_eq!(err.message(), UNEXPECTED_CANCEL);
        assert_eq!(err.ids(), ids);
    }

    #[tokio::test]
    async fn multisig_place_reports_each_response_shape() {
        let cloids = vec![cloid(1), cloid(2)];

        let server = Server::start(500, BOOM).await;
        let err = multisig_place(&server).await.unwrap_err();
        assert_eq!(err.message(), HTTP_500);
        assert_eq!(err.ids(), cloids);
        let Action::MultiSig(multisig) = sent_action(&server) else {
            panic!("expected a multiSig action");
        };
        assert!(matches!(*multisig.payload.action, Action::Order(_)));

        let err = multisig_place(&Server::start(200, REJECTED).await)
            .await
            .unwrap_err();
        assert_eq!(err.message(), "Insufficient margin");

        let statuses = multisig_place(&Server::start(200, ORDER_OK).await)
            .await
            .unwrap();
        assert_eq!(format!("{statuses:?}"), "[Resting { oid: 7, cloid: None }]");

        let err = multisig_place(&Server::start(200, CANCEL_OK).await)
            .await
            .unwrap_err();
        assert_eq!(err.message(), UNEXPECTED_CANCEL);
        assert_eq!(err.ids(), cloids);
    }

    #[tokio::test]
    async fn multisig_send_usdc_signs_with_the_send_time_and_submits_with_the_builder_nonce() {
        let lead = signer();
        let send = UsdSend {
            destination: Address::repeat_byte(8),
            amount: Decimal::ONE,
            time: 42,
        };

        let server = Server::start(200, DEFAULT_OK).await;
        server
            .client()
            .multi_sig(&lead, Address::repeat_byte(7), 99)
            .send_usdc(send.clone())
            .await
            .unwrap();
        let request = server.request();
        assert_eq!(request.path, "/exchange");
        let request = request.action();
        assert_eq!(request.nonce, 99);
        let Action::MultiSig(multisig) = request.action else {
            panic!("expected a multiSig action");
        };
        let Action::UsdSend(inner) = *multisig.payload.action else {
            panic!("expected a usdSend inner action");
        };
        assert_eq!(inner.time, 42);

        let err = Server::start(500, BOOM)
            .await
            .client()
            .multi_sig(&lead, Address::repeat_byte(7), 99)
            .send_usdc(send.clone())
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), HTTP_500);

        let err = Server::start(200, ORDER_OK)
            .await
            .client()
            .multi_sig(&lead, Address::repeat_byte(7), 99)
            .send_usdc(send)
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "unexpected response: Ok(Order { statuses: [Resting { oid: 7, cloid: None }] })"
        );
    }

    #[tokio::test]
    async fn multisig_approve_agent_submits_one_multisig_request() {
        let lead = signer();
        let server = Server::start(200, DEFAULT_OK).await;
        server
            .client()
            .multi_sig(&lead, Address::repeat_byte(7), 99)
            .approve_agent(Address::repeat_byte(6), "bot".into())
            .await
            .unwrap();
        let request = server.request().action();
        assert_eq!(request.nonce, 99);
        let Action::MultiSig(multisig) = request.action else {
            panic!("expected a multiSig action");
        };
        let Action::ApproveAgent(inner) = *multisig.payload.action else {
            panic!("expected an approveAgent inner action");
        };
        assert_eq!(inner.nonce, 99);
        assert_eq!(inner.agent_name.as_deref(), Some("bot"));
    }

    #[tokio::test]
    async fn send_reports_http_and_parse_errors() {
        let req = || {
            Action::Noop
                .sign_sync(&signer(), 1, None, None, Chain::Mainnet)
                .unwrap()
        };

        let server = Server::start(500, BOOM).await;
        let err = server.client().send(req()).await.unwrap_err();
        assert_eq!(err.to_string(), HTTP_500);
        assert!(matches!(sent_action(&server), Action::Noop));

        let err = Server::start(200, NOT_JSON)
            .await
            .client()
            .send(req())
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "body=not json");
        assert!(format!("{err:#}").starts_with("body=not json: "), "{err:#}");

        let resp = Server::start(200, REJECTED)
            .await
            .client()
            .send(req())
            .await
            .unwrap();
        assert!(matches!(resp, Response::Err(ref err) if err == "Insufficient margin"));
    }

    #[tokio::test]
    async fn sign_and_send_sync_reports_parse_errors_with_their_cause() {
        let err = Server::start(200, NOT_JSON)
            .await
            .client()
            .noop(&signer(), 1, None, None)
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "body=not json");
        assert!(format!("{err:#}").starts_with("body=not json: "), "{err:#}");

        let err = Server::start(200, REJECTED)
            .await
            .client()
            .noop(&signer(), 1, None, None)
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "Insufficient margin");
    }

    #[tokio::test]
    async fn send_info_request_labels_its_errors() {
        let req = InfoRequest::ExchangeStatus;

        let server = Server::start(500, BOOM).await;
        let err = server
            .client()
            .send_info_request::<ExchangeStatus>("probe", &req)
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "[probe] HTTP 500 Internal Server Error body=boom"
        );
        let request = server.request();
        assert_eq!(request.path, "/info");
        assert_eq!(request.body, r#"{"type":"exchangeStatus"}"#);

        let err = Server::start(200, NOT_JSON)
            .await
            .client()
            .send_info_request::<ExchangeStatus>("probe", &req)
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "[probe] body=not json");
        assert!(
            format!("{err:#}").starts_with("[probe] body=not json: "),
            "{err:#}"
        );
    }

    #[tokio::test]
    async fn user_signed_actions_go_through_send() {
        let server = Server::start(500, BOOM).await;
        let err = server
            .client()
            .link_staking_user(&signer(), Address::repeat_byte(5), false, 1)
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), HTTP_500);
        assert!(matches!(sent_action(&server), Action::LinkStakingUser(_)));

        let server = Server::start(200, DEFAULT_OK).await;
        server
            .client()
            .approve_agent(&signer(), Address::repeat_byte(6), String::new(), 1)
            .await
            .unwrap();
        assert!(matches!(sent_action(&server), Action::ApproveAgent(_)));
    }

    #[tokio::test]
    async fn transfers_between_spot_and_perps_set_the_direction() {
        let server = Server::start(200, DEFAULT_OK).await;
        server
            .client()
            .transfer_to_spot(&signer(), usdc(), Decimal::ONE, 1)
            .await
            .unwrap();
        let Action::SendAsset(to_spot) = sent_action(&server) else {
            panic!("expected a sendAsset action");
        };

        let server = Server::start(200, DEFAULT_OK).await;
        server
            .client()
            .transfer_to_perps(&signer(), usdc(), Decimal::ONE, 1)
            .await
            .unwrap();
        let Action::SendAsset(to_perps) = sent_action(&server) else {
            panic!("expected a sendAsset action");
        };

        assert_eq!(to_spot.source_dex, to_perps.destination_dex);
        assert_eq!(to_spot.destination_dex, to_perps.source_dex);
        assert_eq!(to_spot.destination_dex, "spot");

        let client = Client::new(Chain::Mainnet);
        let err = client
            .transfer_to_spot(&signer(), token("PURR"), Decimal::ONE, 1)
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "only USDC is accepted, tried to transfer PURR"
        );
        let err = client
            .transfer_to_perps(&signer(), token("PURR"), Decimal::ONE, 1)
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "only USDC is accepted, tried to transfer PURR"
        );
    }

    /// `send` overrides the client timeout with 5 seconds; the other paths keep the
    /// client's own. A 1 second client and a 2 second reply tell them apart.
    #[tokio::test]
    async fn send_uses_its_own_timeout_and_the_rest_use_the_clients() {
        let server = Server::start_delayed(200, DEFAULT_OK, Duration::from_secs(2)).await;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(1))
            .build()
            .unwrap();
        let client = server.client().with_http_client(http);

        let signer = signer();
        let req = Action::Noop
            .sign_sync(&signer, 1, None, None, Chain::Mainnet)
            .unwrap();
        let (send, noop, info, link) = tokio::join!(
            client.send(req),
            client.noop(&signer, 1, None, None),
            client.send_info_request::<ExchangeStatus>("probe", &InfoRequest::ExchangeStatus),
            client.link_staking_user(&signer, Address::repeat_byte(5), false, 1),
        );

        send.unwrap().into_default().unwrap();
        link.unwrap();
        for err in [noop.unwrap_err(), info.unwrap_err()] {
            let err = err.downcast::<reqwest::Error>().unwrap();
            assert!(err.is_timeout(), "{err}");
        }
    }

    #[tokio::test]
    async fn non_2xx_responses_expose_structured_http_error_and_retry_after() {
        let server = Server::start_with_headers(
            429,
            &[("Retry-After", "7"), ("X-Request-Id", "req-42")],
            "rate limited",
        )
        .await;
        let client = server.client();

        let info_err = client
            .candle_snapshot("BTC", CandleInterval::OneMinute, 0, 1_000)
            .await
            .unwrap_err();
        let http = info_err.downcast_ref::<HttpError>().unwrap();
        assert!(http.is_rate_limited());
        assert_eq!(http.status, reqwest::StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(http.label.as_deref(), Some("candle_snapshot"));
        assert_eq!(http.body, "rate limited");
        assert_eq!(http.retry_after, Some(Duration::from_secs(7)));
        assert_eq!(http.headers["x-request-id"], "req-42");
        assert_eq!(
            info_err.to_string(),
            "[candle_snapshot] HTTP 429 Too Many Requests body=rate limited"
        );

        let exchange_err = client.noop(&signer(), 1, None, None).await.unwrap_err();
        let http = exchange_err.downcast_ref::<HttpError>().unwrap();
        assert!(http.is_rate_limited());
        assert_eq!(http.label, None);
        assert_eq!(http.retry_after, Some(Duration::from_secs(7)));
        assert_eq!(
            exchange_err.to_string(),
            "HTTP 429 Too Many Requests body=rate limited"
        );
    }
}
