//! HyperCore L1 chain interactions.
//!
//! This module provides functionality for interacting with Hyperliquid's native L1 chain,
//! including trading operations, market data queries, and asset transfers.
//!
//! # Components
//!
//! - `HttpClient`: HTTP client for API interactions (orders, queries, transfers)
//! - `WebSocket`: Real-time WebSocket connection for market data and order updates
//! - Market types: [`PerpMarket`], [`SpotMarket`], [`SpotToken`]
//! - Order types and operations in the [`types`] module
//!
//! # Examples
//!
//! ## Query Markets
//!
//! ```no_run
//! # fn main() {
//! # #[cfg(feature = "http")]
//! # {
//! use hypersdk::hypercore;
//!
//! # async fn example() -> anyhow::Result<()> {
//! let client = hypercore::mainnet();
//!
//! // Get perpetual markets
//! let perps = client.perps().await?;
//! for market in perps {
//!     println!("{}: max leverage {}x", market.name, market.max_leverage);
//! }
//!
//! // Get spot markets
//! let spots = client.spot().await?;
//! for market in spots {
//!     println!("{}", market.symbol());
//! }
//! # Ok(())
//! # }
//! # }
//! # }
//! ```
//!
//! ## WebSocket Market Data
//!
//! ```no_run
//! # fn main() {
//! # #[cfg(feature = "ws")]
//! # {
//! use hypersdk::hypercore::{self, types::*, ws::Event};
//! use futures::StreamExt;
//!
//! # async fn example() -> anyhow::Result<()> {
//! let mut ws = hypercore::mainnet_ws();
//!
//! // Subscribe to trades and order book
//! ws.subscribe(Subscription::Trades { coin: "BTC".into() });
//! ws.subscribe(Subscription::L2Book {
//!     coin: "BTC".into(),
//!     n_sig_figs: None,
//!     mantissa: None,
//!     fast: false,
//! });
//!
//! while let Some(event) = ws.next().await {
//!     let Event::Message(msg) = event else { continue };
//!     match msg {
//!         Incoming::Trades(trades) => {
//!             for trade in trades {
//!                 println!("{} @ {} size {}", trade.side, trade.px, trade.sz);
//!             }
//!         }
//!         Incoming::L2Book(book) => {
//!             println!("Book update for {}", book.coin);
//!         }
//!         _ => {}
//!     }
//! }
//! # Ok(())
//! # }
//! # }
//! # }
//! ```
//!
//! ## Place Orders
//!
//! ```no_run
//! # fn main() {
//! # #[cfg(feature = "http")]
//! # {
//! use hypersdk::hypercore::{self, types::*, PrivateKeySigner};
//!
//! # async fn example() -> anyhow::Result<()> {
//! let client = hypercore::mainnet();
//! let signer: PrivateKeySigner = "your_private_key".parse()?;
//!
//! // Example order placement - requires dec!() macro and timestamp
//! // See the crate documentation for complete examples
//! # Ok(())
//! # }
//! # }
//! # }
//! ```

pub mod error;
#[cfg(feature = "http")]
pub mod http;
pub mod signing;
#[cfg(test)]
mod signing_tests;
pub mod types;
mod utils;
#[cfg(feature = "ws")]
pub mod ws;

use std::{
    hash::Hash,
    sync::atomic::{self, AtomicU64},
};

/// Reimport signers.
pub use alloy::signers::local::PrivateKeySigner;
use alloy::{
    dyn_abi::Eip712Domain,
    primitives::{B128, U256, address},
};
use anyhow::Context;
use chrono::Utc;
use either::Either;
/// Re-export error types.
pub use error::{ActionError, ApiError};
#[cfg(feature = "http")]
use reqwest::IntoUrl;
use rust_decimal::{Decimal, MathematicalOps, RoundingStrategy, prelude::ToPrimitive};
use serde::{Deserialize, Serialize};
/// Re-import types.
pub use types::*;
#[cfg(any(feature = "http", feature = "ws"))]
use url::Url;

use crate::{
    Address,
    units::{from_wei, to_wei},
};

/// Client order ID (cloid).
///
/// A 128-bit identifier that clients can assign to their orders for tracking purposes.
/// This allows you to reference orders by your own ID instead of the exchange-assigned order ID.
pub type Cloid = B128;

/// Order identifier that can be either an exchange-assigned order ID or a client order ID.
///
/// - `Left(u64)`: Exchange-assigned order ID (oid)
/// - `Right(Cloid)`: Client-assigned order ID (cloid)
pub type OidOrCloid = Either<u64, Cloid>;

/// Re-export of the HTTP client for HyperCore API interactions.
///
/// Use this client for placing orders, querying balances, and managing positions.
#[cfg(feature = "http")]
pub use http::Client as HttpClient;
/// Re-export of the WebSocket connection for real-time market data.
///
/// Use this for subscribing to trades, order books, and order updates.
#[cfg(feature = "ws")]
pub use ws::Connection as WebSocket;

/// Thread-safe nonce generator for Hyperliquid transactions.
///
/// Hyperliquid requires each transaction to have a unique, monotonically increasing nonce
/// to prevent replay attacks. This handler generates nonces based on the current timestamp
/// in milliseconds, ensuring uniqueness even under high-frequency trading scenarios.
///
/// # Thread Safety
///
/// This struct uses atomic operations and is safe to share across threads. Multiple threads
/// can call `next()` concurrently without external synchronization.
///
/// # Nonce Generation Strategy
///
/// 1. Starts with the current timestamp in milliseconds
/// 2. Increments by 1 for each subsequent call
/// 3. If the nonce falls behind the current time by more than 300ms, jumps to current time
/// 4. This ensures nonces stay close to real time while maintaining uniqueness
///
/// # Example
///
/// ```
/// use hypersdk::hypercore::NonceHandler;
///
/// let handler = NonceHandler::default();
///
/// // Generate sequential nonces
/// let nonce1 = handler.next();
/// let nonce2 = handler.next();
/// assert!(nonce2 > nonce1);
///
/// // Nonces are always unique and increasing
/// for _ in 0..1000 {
///     let n = handler.next();
///     assert!(n > nonce1);
/// }
/// ```
///
/// # Use with HTTP Client
///
/// ```no_run
/// # fn main() {
/// # #[cfg(feature = "http")]
/// # {
/// use hypersdk::hypercore::{self, NonceHandler};
///
/// # async fn example() -> anyhow::Result<()> {
/// let client = hypercore::mainnet();
/// let nonce_handler = NonceHandler::default();
///
/// // Use for multiple transactions
/// let nonce1 = nonce_handler.next();
/// let nonce2 = nonce_handler.next();
/// # Ok(())
/// # }
/// # }
/// # }
/// ```
pub struct NonceHandler {
    nonce: AtomicU64,
}

/// An outcome order book — one tradable side of an outcome.
///
/// Each [`OutcomeInfo`] produces N order books (one per [`OutcomeSideSpec`]).
/// The market field stores the Hyperliquid asset index directly:
/// `100_000_000 + outcome_id * 10 + side_index`, where side_index is the side's position in
/// [`OutcomeInfo::side_specs`].
#[derive(Debug, Clone)]
pub struct OutcomeMarket {
    /// Outcome metadata
    pub info: OutcomeInfo,
    /// Side name (e.g., "Yes", "No")
    pub side: String,
    /// Hyperliquid asset index (usable directly in orders)
    pub market: usize,
}

impl OutcomeMarket {
    /// Exchange coin name used for WebSocket subscriptions (e.g., "#42").
    ///
    /// Strips the outcome namespace offset from the asset index to get the
    /// raw encoding (`outcome * 10 + side_index`).
    #[must_use]
    pub fn coin(&self) -> String {
        format!("#{}", self.market - 100_000_000)
    }
}

impl PartialEq for OutcomeMarket {
    fn eq(&self, other: &Self) -> bool {
        self.market == other.market
    }
}

impl Eq for OutcomeMarket {}

/// Trait for any tradeable market on Hyperliquid.
///
/// Provides access to the properties needed for order placement:
/// the asset index and price tick table.
///
/// Implemented for [`PerpMarket`], [`SpotMarket`], and [`OutcomeMarket`].
pub trait Market: private::Sealed {
    /// Asset index used in API order requests.
    fn asset_index(&self) -> usize;

    /// Price tick configuration for rounding prices to valid ticks.
    fn tick_table(&self) -> PriceTick;
}

mod private {
    /// Seals [`super::Market`] so only this crate can implement it.
    pub trait Sealed {}

    impl Sealed for super::PerpMarket {}
    impl Sealed for super::SpotMarket {}
    impl Sealed for super::OutcomeMarket {}

    // Also seal references so `&PerpMarket`, `&SpotMarket`, etc. work with `impl Market`.
    impl<T: Sealed> Sealed for &T {}
}

impl Market for PerpMarket {
    fn asset_index(&self) -> usize {
        self.index
    }

    fn tick_table(&self) -> PriceTick {
        self.table
    }
}

impl Market for SpotMarket {
    fn asset_index(&self) -> usize {
        self.index
    }

    fn tick_table(&self) -> PriceTick {
        self.table
    }
}

impl Market for OutcomeMarket {
    fn asset_index(&self) -> usize {
        self.market
    }

    fn tick_table(&self) -> PriceTick {
        // Outcomes trade between 0 and 1; use a perp-style tick with no sz_decimals limit.
        PriceTick::for_perp(0)
    }
}

// Blanket impl so `&PerpMarket`, `&SpotMarket`, `&OutcomeMarket` also satisfy `impl Market`.
impl<T: Market> Market for &T {
    fn asset_index(&self) -> usize {
        (*self).asset_index()
    }

    fn tick_table(&self) -> PriceTick {
        (*self).tick_table()
    }
}

impl Default for NonceHandler {
    fn default() -> Self {
        let now = Utc::now().timestamp_millis() as u64;
        Self {
            nonce: AtomicU64::new(now),
        }
    }
}

impl NonceHandler {
    /// Generates the next unique nonce for a transaction.
    ///
    /// This method is thread-safe and can be called concurrently from multiple threads.
    /// It guarantees that:
    /// - Each returned nonce is unique
    /// - Nonces are monotonically increasing
    /// - Nonces stay reasonably close to the current timestamp
    ///
    /// # Algorithm
    ///
    /// 1. Gets the current time in milliseconds
    /// 2. Atomically increments the internal nonce counter
    /// 3. If the counter has fallen behind current time by >300ms, resets to current time
    /// 4. Otherwise returns the incremented counter value
    ///
    /// # Returns
    ///
    /// A unique nonce suitable for use in Hyperliquid transactions.
    ///
    /// # Example
    ///
    /// ```
    /// use std::sync::Arc;
    /// use hypersdk::hypercore::NonceHandler;
    ///
    /// let handler = Arc::new(NonceHandler::default());
    /// let nonce = handler.next();
    /// println!("Transaction nonce: {}", nonce);
    /// ```
    pub fn next(&self) -> u64 {
        let now = Utc::now().timestamp_millis() as u64;

        let prev = self.nonce.load(atomic::Ordering::Relaxed);
        if prev + 300 < now {
            self.nonce.fetch_max(now, atomic::Ordering::Relaxed);
        }

        self.nonce.fetch_add(1, atomic::Ordering::Relaxed)
    }
}

/// Chain identifier for Hyperliquid operations.
///
/// This determines which network-specific constants to use for signatures and operations.
///
/// # Serialization
///
/// Serializes to PascalCase format: "Mainnet" or "Testnet".
/// This format is required by the Hyperliquid API.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    derive_more::Display,
    derive_more::FromStr,
    derive_more::IsVariant,
)]
#[serde(rename_all = "PascalCase")]
pub enum Chain {
    /// Mainnet chain
    #[display("Mainnet")]
    Mainnet,
    /// Testnet chain
    #[display("Testnet")]
    Testnet,
}

impl Chain {
    /// Returns the Arbitrum chain ID for EIP-712 signatures based on the chain.
    ///
    /// This method returns the appropriate Arbitrum chain ID to use in EIP-712 signature
    /// domains for actions like USDC transfers, spot sends, and asset transfers.
    ///
    /// # Returns
    ///
    /// - Mainnet: `"0xa4b1"` (Arbitrum One mainnet chain ID)
    /// - Testnet: `"0x66eee"` (Hyperliquid testnet chain ID)
    ///
    /// # Example
    ///
    /// ```rust
    /// use hypersdk::hypercore::Chain;
    ///
    /// let mainnet = Chain::Mainnet;
    /// assert_eq!(mainnet.arbitrum_id(), "0xa4b1");
    ///
    /// let testnet = Chain::Testnet;
    /// assert_eq!(testnet.arbitrum_id(), "0x66eee");
    /// ```
    pub fn arbitrum_id(&self) -> &'static str {
        if self.is_mainnet() {
            ARBITRUM_MAINNET_CHAIN_ID
        } else {
            ARBITRUM_TESTNET_CHAIN_ID
        }
    }

    /// Returns the EIP-712 domain for this chain.
    ///
    /// The domain is used for EIP-712 typed data signatures in cross-chain operations.
    /// Returns the appropriate domain based on whether this is mainnet or testnet.
    ///
    /// # Returns
    ///
    /// - [`ARBITRUM_MAINNET_EIP712_DOMAIN`] for mainnet chains
    /// - [`ARBITRUM_TESTNET_EIP712_DOMAIN`] for testnet chains
    ///
    /// # Example
    ///
    /// ```rust
    /// use hypersdk::hypercore::Chain;
    ///
    /// let mainnet_domain = Chain::Mainnet.domain();
    /// let testnet_domain = Chain::Testnet.domain();
    /// ```
    pub fn domain(&self) -> Eip712Domain {
        if self.is_mainnet() {
            ARBITRUM_MAINNET_EIP712_DOMAIN
        } else {
            ARBITRUM_TESTNET_EIP712_DOMAIN
        }
    }
}

/// Arbitrum One mainnet chain ID for EIP-712 signatures.
///
/// This chain ID is used in EIP-712 signature domains for cross-chain operations
/// involving Arbitrum, such as:
/// - USDC transfers between HyperCore and Arbitrum
/// - Spot token transfers
/// - Asset transfers to/from HyperEVM
///
/// # Value
///
/// `0xa4b1` - The standard Arbitrum One mainnet chain ID (decimal: 42161)
///
/// # Usage
///
/// This constant should be used as the `signature_chain_id` field when creating
/// actions like `UsdSend`, `SpotSend`, or `SendAsset` on mainnet.
///
/// # Example
///
/// ```no_run
/// use hypersdk::hypercore::{ARBITRUM_MAINNET_CHAIN_ID, types::UsdSend, Chain};
///
/// // Example UsdSend construction - requires dec!() macro
/// // let usd_send = UsdSend { ... };
/// ```
///
/// # See Also
///
/// - [`ARBITRUM_TESTNET_CHAIN_ID`]: For testnet operations
/// - [`Chain::arbitrum_id()`]: Helper method to get the correct ID based on chain
pub const ARBITRUM_MAINNET_CHAIN_ID: &str = "0xa4b1";

/// Arbitrum Sepolia chain ID for EIP-712 signatures on testnet.
///
/// This chain ID is used in EIP-712 signature domains for testnet operations
/// involving asset transfers and cross-chain operations on Hyperliquid testnet.
///
/// # Value
///
/// `0x66eee` - The Arbitrum Sepolia chain ID (decimal: 421614)
///
/// # Important Notes
///
/// - Used as the signature chain ID for testnet operations
/// - Also used for multisig operations on both mainnet and testnet
///
/// # Usage
///
/// This constant should be used as the `signature_chain_id` field when creating
/// actions like `UsdSend`, `SpotSend`, or `SendAsset` on testnet.
///
/// # Example
///
/// ```no_run
/// use hypersdk::hypercore::{ARBITRUM_TESTNET_CHAIN_ID, types::UsdSend, Chain};
///
/// // Example UsdSend construction - requires dec!() macro
/// // let usd_send = UsdSend { ... };
/// ```
///
/// # See Also
///
/// - [`ARBITRUM_MAINNET_CHAIN_ID`]: For mainnet operations
/// - [`Chain::arbitrum_id()`]: Helper method to get the correct ID based on chain
pub const ARBITRUM_TESTNET_CHAIN_ID: &str = "0x66eee";

/// USDC contract address on HyperEVM.
///
/// Note: This address differs from the one linked in HyperCore documentation.
/// Use this address when interacting with USDC on HyperEVM.
pub const USDC_CONTRACT_IN_EVM: Address = address!("0xb88339CB7199b77E23DB6E890353E22632Ba630f");

/// Creates a mainnet HTTP client for HyperCore.
///
/// This is a convenience function that creates a client pointing to the default mainnet API.
///
/// # Example
///
/// ```
/// # fn main() {
/// # #[cfg(feature = "http")]
/// # {
/// use hypersdk::hypercore;
///
/// let client = hypercore::mainnet();
/// # }
/// # }
/// ```
#[inline(always)]
#[cfg(feature = "http")]
pub fn mainnet() -> HttpClient {
    HttpClient::new(Chain::Mainnet)
}

/// Creates a testnet HTTP client for HyperCore.
///
/// This is a convenience function that creates a client pointing to the default testnet API.
///
/// # Example
///
/// ```
/// # fn main() {
/// # #[cfg(feature = "http")]
/// # {
/// use hypersdk::hypercore;
///
/// let client = hypercore::testnet();
/// # }
/// # }
/// ```
#[inline(always)]
#[cfg(feature = "http")]
pub fn testnet() -> HttpClient {
    HttpClient::new(Chain::Testnet)
}

/// Creates a mainnet WebSocket connection for HyperCore.
///
/// This is a convenience function that creates a WebSocket connection to the mainnet API.
///
/// # Example
///
/// ```
/// # fn main() {
/// # #[cfg(feature = "ws")]
/// # {
/// use hypersdk::hypercore;
/// use futures::StreamExt;
///
/// # async fn example() {
/// let mut ws = hypercore::mainnet_ws();
/// // Subscribe to market data
/// # }
/// # }
/// # }
/// ```
#[inline(always)]
#[cfg(feature = "ws")]
pub fn mainnet_ws() -> WebSocket {
    WebSocket::new(mainnet_websocket_url())
}

/// Returns the default mainnet HTTP API URL.
///
/// URL: `https://api.hyperliquid.xyz`
#[inline(always)]
#[cfg(feature = "http")]
pub fn mainnet_url() -> Url {
    "https://api.hyperliquid.xyz".parse().unwrap()
}

/// Returns the default mainnet WebSocket URL.
///
/// URL: `wss://api.hyperliquid.xyz/ws`
#[inline(always)]
#[cfg(feature = "ws")]
pub fn mainnet_websocket_url() -> Url {
    "wss://api.hyperliquid.xyz/ws".parse().unwrap()
}

/// Returns the default testnet HTTP API URL.
///
/// URL: `https://api.hyperliquid-testnet.xyz`
#[inline(always)]
#[cfg(feature = "http")]
pub fn testnet_url() -> Url {
    "https://api.hyperliquid-testnet.xyz".parse().unwrap()
}

/// Returns the default testnet WebSocket URL.
///
/// URL: `wss://api.hyperliquid-testnet.xyz/ws`
#[inline(always)]
#[cfg(feature = "ws")]
pub fn testnet_websocket_url() -> Url {
    "wss://api.hyperliquid-testnet.xyz/ws".parse().unwrap()
}

/// Creates a testnet WebSocket connection for HyperCore.
///
/// This is a convenience function that creates a WebSocket connection to the testnet API.
///
/// # Example
///
/// ```
/// # fn main() {
/// # #[cfg(feature = "ws")]
/// # {
/// use hypersdk::hypercore;
/// use futures::StreamExt;
///
/// # async fn example() {
/// let mut ws = hypercore::testnet_ws();
/// // Subscribe to market data
/// # }
/// # }
/// # }
/// ```
#[inline(always)]
#[cfg(feature = "ws")]
pub fn testnet_ws() -> WebSocket {
    WebSocket::new(testnet_websocket_url())
}

/// Price tick configuration for determining valid price increments.
///
/// Hyperliquid enforces different tick size constraints for spot and perpetual markets.
/// This struct provides O(1) tick size calculation using a unified significant figures algorithm.
///
/// # Algorithm
///
/// The tick size is calculated to maintain **5 significant figures** while respecting
/// market-specific decimal constraints:
///
/// ```text
/// sig_figs = floor(log10(price)) + 1        // Number of integer digits
/// decimals = 5 - sig_figs                    // Decimal places needed for 5 sig figs
/// max_decimals = clamp(decimals, 0, max_decimals)
/// tick = 10^(-max_decimals)
/// ```
///
/// # Market Types
///
/// ## Spot Markets
/// - **Max decimals**: 8 (max_decimals = 8 - sz_decimals)
/// - Higher `max_decimals` allows finer tick sizes for low-priced assets
/// - Example: PURR/USDC with sz_decimals=0 → max_decimals=8 → tick can be as fine as 10^-8
///
/// ## Perpetual Markets
/// - **Max decimals**: 6 (max_decimals = 6 - sz_decimals)
/// - BTC (sz_decimals=5): max_decimals=1, allows up to 1 decimal place
/// - SOL (sz_decimals=2): max_decimals=4, allows up to 4 decimal places
///
/// # Examples
///
/// ```text
/// BTC perpetual (sz_decimals=5, max_decimals=1):
/// - Price 93231 (5 digits): decimals = 5-5 = 0, clamp(0,0,1) = 0 → tick = 10^0 = 1
/// - Price 93231.23 rounds to 93231
///
/// SOL perpetual (sz_decimals=2, max_decimals=4):
/// - Price 137 (3 digits): decimals = 5-3 = 2, clamp(2,0,4) = 2 → tick = 10^-2 = 0.01
/// - Price 137.23025 rounds to 137.23
///
/// - Price 99 (2 digits): decimals = 5-2 = 3, clamp(3,0,4) = 3 → tick = 10^-3 = 0.001
/// - Price 99.98241 rounds to 99.982
/// ```
///
/// See: <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/tick-and-lot-size>
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PriceTick {
    /// Maximum decimal places allowed for this market.
    /// - Spot: max_decimals = 8 - sz_decimals
    /// - Perp: max_decimals = 6 - sz_decimals
    max_decimals: i64,
}

impl PriceTick {
    /// Creates a price tick configuration for a spot market.
    ///
    /// For spot markets, max decimal places is 8.
    /// Uses: max_decimals = 8 - sz_decimals
    ///
    /// See: <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/tick-and-lot-size>
    pub fn for_spot(sz_decimals: i64) -> Self {
        Self {
            max_decimals: 8 - sz_decimals,
        }
    }

    /// Creates a price tick configuration for a perpetual market.
    ///
    /// For perps, the max significant figures is 5 and max decimal places is 6.
    /// Uses: max_decimals = 6 - sz_decimals
    ///
    /// See: <https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/tick-and-lot-size>
    pub fn for_perp(sz_decimals: i64) -> Self {
        Self {
            max_decimals: 6 - sz_decimals,
        }
    }

    /// Returns the valid tick size for a given price.
    ///
    /// The tick size determines the minimum price increment for orders at this price level.
    /// This implementation maintains 5 significant figures while respecting market-specific
    /// decimal constraints.
    ///
    /// Returns `None` if the price is invalid (zero, negative, or causes calculation overflow).
    ///
    /// # Algorithm
    ///
    /// 1. Calculate number of integer digits: `sig_figs = floor(log10(price)) + 1`
    /// 2. Calculate decimals needed for 5 sig figs: `decimals = 5 - sig_figs`
    /// 3. Clamp to market limits: `max_decimals = clamp(decimals, 0, max_decimals)`
    /// 4. Return tick size: `tick = 10^(-max_decimals)`
    ///
    /// # Examples
    ///
    /// Example: tick_for() calculates tick size based on price.
    /// See the PriceTick documentation for calculation details.
    pub fn tick_for(&self, price: Decimal) -> Option<Decimal> {
        // `Decimal::log10` panics on zero and on negatives, and `clamp` panics when
        // `min > max`, which is what a market whose `sz_decimals` exceeds its decimal
        // budget produces. Reject both before either is reached: the documented
        // contract for an invalid price is `None`, not an unwind.
        if price <= Decimal::ZERO || self.max_decimals < 0 {
            return None;
        }

        let sig_figs = price.log10();
        // Integer digits = floor(log10(price)) + 1. ceil() and floor+1 agree
        // except when log10(price) is exact (price a power of ten), where
        // ceil() undercounts by one and yields a tick ten times too fine.
        let sig_figs_n = sig_figs.floor().to_i32()? as i64 + 1;
        let decimals = 5_i64 - sig_figs_n;
        let max_decimals = decimals.clamp(0, self.max_decimals);
        // `powi` panics with "Pow overflowed" past `Decimal`'s 28-place scale, which a
        // market claiming more than 28 decimals reaches. `checked_powi` gives the `None`
        // the contract promises.
        Decimal::TEN.checked_powi(-max_decimals)
    }

    /// Rounds a price to the nearest valid tick.
    ///
    /// Returns `None` if the price is invalid or cannot be rounded.
    ///
    /// # Example
    ///
    /// Example: round() rounds price to nearest valid tick.
    /// See the PriceTick documentation for rounding details.
    pub fn round(&self, price: Decimal) -> Option<Decimal> {
        let tick = self.tick_for(price)?;
        // Use MidpointTowardZero strategy (round half dow)
        let rounded =
            (price / tick).round_dp_with_strategy(0, RoundingStrategy::MidpointTowardZero) * tick;
        Some(rounded)
    }

    /// Rounds a price to the nearest valid tick based on order side and aggressiveness.
    ///
    /// This method provides directional rounding control to optimize order placement strategy.
    /// Unlike the neutral [`round`](Self::round) method, this allows you to specify whether
    /// you want conservative (safer) or aggressive (more likely to fill) pricing.
    ///
    /// # Parameters
    ///
    /// - `side`: The order side ([`Side::Bid`] for buy orders, [`Side::Ask`] for sell orders)
    /// - `price`: The price to round to a valid tick
    /// - `conservative`: Rounding strategy flag
    ///   - `true`: Conservative rounding (safer for maker, less likely to fill immediately)
    ///   - `false`: Aggressive rounding (favors taker, more likely to fill immediately)
    ///
    /// # Rounding Behavior
    ///
    /// The rounding direction depends on both the order side and the conservative flag:
    ///
    /// | Side | Conservative | Direction | Rationale |
    /// |------|-------------|-----------|-----------|
    /// | Ask (Sell) | `true` | **UP** | Higher sell price → safer for seller, less likely to fill |
    /// | Ask (Sell) | `false` | **DOWN** | Lower sell price → more competitive, more likely to fill |
    /// | Bid (Buy) | `true` | **DOWN** | Lower buy price → safer for buyer, less likely to fill |
    /// | Bid (Buy) | `false` | **UP** | Higher buy price → more competitive, more likely to fill |
    ///
    /// # Use Cases
    ///
    /// **Conservative (Maker Strategy)**
    /// - Use when placing limit orders away from the market price
    /// - Prioritizes better execution price over fill likelihood
    /// - Suitable for market making or accumulating positions over time
    ///
    /// **Aggressive (Taker Strategy)**
    /// - Use when you want orders to fill quickly
    /// - Prioritizes execution certainty over price optimization
    /// - Suitable for closing positions urgently or market taking
    ///
    /// # Returns
    ///
    /// - `Some(Decimal)`: The rounded price at a valid tick
    /// - `None`: If the price is invalid (zero, negative, or causes overflow)
    ///
    /// # Examples
    ///
    /// Example: round_by_side() provides directional rounding.
    /// Conservative rounding favors better price, aggressive favors faster fill.
    /// See the PriceTick documentation for rounding strategy details.
    ///
    /// # See Also
    ///
    /// - [`round`](Self::round): Neutral rounding (midpoint toward zero)
    /// - [`tick_for`](Self::tick_for): Get the tick size for a given price
    pub fn round_by_side(&self, side: Side, price: Decimal, conservative: bool) -> Option<Decimal> {
        let tick = self.tick_for(price)?;
        let strategy = match (side, conservative) {
            (Side::Ask, true) | (Side::Bid, false) => {
                // Round up: higher price for asks (safer), higher price for bids (aggressive)
                RoundingStrategy::ToPositiveInfinity
            }
            (Side::Ask, false) | (Side::Bid, true) => {
                // Round down: lower price for asks (aggressive), lower price for bids (safer)
                RoundingStrategy::ToNegativeInfinity
            }
        };
        let rounded = (price / tick).round_dp_with_strategy(0, strategy) * tick;
        Some(rounded)
    }
}

/// Perpetual futures contract market.
///
/// Represents a perpetual (non-expiring) futures contract on Hyperliquid.
/// Perpetual contracts allow traders to speculate on price movements with leverage.
///
/// # Example
///
/// ```no_run
/// # fn main() {
/// # #[cfg(feature = "http")]
/// # {
/// use hypersdk::hypercore;
///
/// # async fn example() -> anyhow::Result<()> {
/// let client = hypercore::mainnet();
/// let perps = client.perps().await?;
///
/// for market in perps {
///     println!("{}: {}x leverage, {} collateral",
///         market.name, market.max_leverage, market.collateral.name);
/// }
/// # Ok(())
/// # }
/// # }
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct PerpMarket {
    /// Market name (e.g., "BTC", "ETH", "xyz:EURC")
    pub name: String,
    /// Market index used in API calls
    pub index: usize,
    /// Number of decimal places supported for sizes
    pub sz_decimals: i64,
    /// Collateral token used for this market (typically USDC)
    pub collateral: SpotToken,
    /// Maximum allowed leverage for this market
    pub max_leverage: u64,
    /// Whether margin is isolated
    pub isolated_margin: bool,
    /// Margin mode for this market
    pub margin_mode: Option<MarginMode>,
    /// The deployer fee scale for this market.
    pub deployer_fee_scale: Option<Decimal>,
    /// Whether growth mode is enabled for this market
    pub growth_mode: bool,
    /// Whether the quote token is aligned for this market
    pub aligned_quote_token: bool,
    /// Whether this market is delisted
    pub delisted: bool,
    /// Price tick configuration for valid price increments
    pub table: PriceTick,
}

impl PartialEq for PerpMarket {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for PerpMarket {}

impl PerpMarket {
    /// Returns the market symbol (same as name for perps).
    #[must_use]
    pub fn symbol(&self) -> &str {
        &self.name
    }

    /// Returns the price tick configuration for this market.
    #[must_use]
    pub fn tick_table(&self) -> &PriceTick {
        &self.table
    }

    /// Returns the tick size for a given price in this market.
    ///
    /// See [`PriceTick::tick_for`] for details on the calculation.
    pub fn tick_for(&self, price: Decimal) -> Option<Decimal> {
        self.table.tick_for(price)
    }

    /// Rounds a price to the nearest valid tick for this market.
    ///
    /// Uses midpoint-toward-zero rounding strategy (round half down).
    ///
    /// Returns `None` if the price is invalid.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # use hypersdk::hypercore::PerpMarket;
    /// # let market: PerpMarket = unimplemented!();
    /// // Example: round_price() rounds to nearest valid tick
    /// // let rounded = market.round_price(price);
    /// ```
    pub fn round_price(&self, price: Decimal) -> Option<Decimal> {
        self.table.round(price)
    }

    /// Rounds a price based on order side and trading strategy.
    ///
    /// This method provides directional rounding to optimize order placement. Use conservative
    /// rounding for limit orders (better price, less likely to fill) or aggressive rounding
    /// for market-taking orders (worse price, more likely to fill).
    ///
    /// # Parameters
    ///
    /// - `side`: Order side ([`Side::Bid`] for buy, [`Side::Ask`] for sell)
    /// - `price`: The price to round
    /// - `conservative`: Rounding strategy
    ///   - `true`: Conservative (maker strategy, better price)
    ///   - `false`: Aggressive (taker strategy, faster fill)
    ///
    /// # Rounding Direction
    ///
    /// | Side | Conservative | Direction | Use Case |
    /// |------|-------------|-----------|----------|
    /// | Ask | `true` | UP | Limit sell away from market |
    /// | Ask | `false` | DOWN | Aggressive sell / market take |
    /// | Bid | `true` | DOWN | Limit buy away from market |
    /// | Bid | `false` | UP | Aggressive buy / market take |
    ///
    /// # Returns
    ///
    /// - `Some(Decimal)`: Rounded price at a valid tick
    /// - `None`: If price is invalid
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use hypersdk::hypercore::{PerpMarket, types::Side};
    /// # let market: PerpMarket = unimplemented!();
    /// // Example: round_by_side() provides directional rounding
    /// // let ask = market.round_by_side(Side::Ask, price, true);
    /// // let bid = market.round_by_side(Side::Bid, price, false);
    /// ```
    ///
    /// # See Also
    ///
    /// - [`PriceTick::round_by_side`]: Detailed explanation of rounding logic
    /// - [`round_price`](Self::round_price): Neutral rounding
    pub fn round_by_side(&self, side: Side, price: Decimal, conservative: bool) -> Option<Decimal> {
        self.table.round_by_side(side, price, conservative)
    }
}

/// Spot market trading pair.
///
/// Represents a spot market where two tokens can be directly exchanged.
/// Each market consists of a base token and a quote token.
///
/// # Example
///
/// ```no_run
/// # fn main() {
/// # #[cfg(feature = "http")]
/// # {
/// use hypersdk::hypercore;
///
/// # async fn example() -> anyhow::Result<()> {
/// let client = hypercore::mainnet();
/// let spots = client.spot().await?;
///
/// for market in spots {
///     println!("{}: {} / {}",
///         market.name, market.tokens[0].name, market.tokens[1].name);
/// }
/// # Ok(())
/// # }
/// # }
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct SpotMarket {
    /// Market name (e.g., "PURR/USDC", "@123")
    pub name: String,
    /// Market index used in API calls (10_000 + spot index)
    pub index: usize,
    /// Base token (first element) and quote token (second element)
    pub tokens: [SpotToken; 2],
    /// Price tick configuration for valid price increments
    pub table: PriceTick,
}

impl SpotMarket {
    /// Returns the trading symbol in "BASE/QUOTE" format.
    #[must_use]
    pub fn symbol(&self) -> String {
        format!("{}/{}", self.tokens[0].name, self.tokens[1].name)
    }

    /// Returns the base token (first token in the pair).
    #[must_use]
    pub fn base(&self) -> &SpotToken {
        &self.tokens[0]
    }

    /// Returns the quote token (second token in the pair).
    #[must_use]
    pub fn quote(&self) -> &SpotToken {
        &self.tokens[1]
    }

    /// Returns the price tick configuration for this market.
    #[must_use]
    pub fn tick_table(&self) -> &PriceTick {
        &self.table
    }

    /// Returns the tick size for a given price in this market.
    ///
    /// See [`PriceTick::tick_for`] for details on the calculation.
    pub fn tick_for(&self, price: Decimal) -> Option<Decimal> {
        self.table.tick_for(price)
    }

    /// Rounds a price to the nearest valid tick for this market.
    ///
    /// Uses midpoint-toward-zero rounding strategy (round half down).
    ///
    /// Returns `None` if the price is invalid.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # use hypersdk::hypercore::SpotMarket;
    /// # let market: SpotMarket = unimplemented!();
    /// // Example: round_price() rounds to nearest valid tick
    /// // let rounded = market.round_price(price);
    /// ```
    pub fn round_price(&self, price: Decimal) -> Option<Decimal> {
        self.table.round(price)
    }

    /// Rounds a price based on order side and trading strategy.
    ///
    /// This method provides directional rounding to optimize order placement. Use conservative
    /// rounding for limit orders (better price, less likely to fill) or aggressive rounding
    /// for market-taking orders (worse price, more likely to fill).
    ///
    /// # Parameters
    ///
    /// - `side`: Order side ([`Side::Bid`] for buy, [`Side::Ask`] for sell)
    /// - `price`: The price to round
    /// - `conservative`: Rounding strategy
    ///   - `true`: Conservative (maker strategy, better price)
    ///   - `false`: Aggressive (taker strategy, faster fill)
    ///
    /// # Rounding Direction
    ///
    /// | Side | Conservative | Direction | Use Case |
    /// |------|-------------|-----------|----------|
    /// | Ask | `true` | UP | Limit sell away from market |
    /// | Ask | `false` | DOWN | Aggressive sell / market take |
    /// | Bid | `true` | DOWN | Limit buy away from market |
    /// | Bid | `false` | UP | Aggressive buy / market take |
    ///
    /// # Returns
    ///
    /// - `Some(Decimal)`: Rounded price at a valid tick
    /// - `None`: If price is invalid
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use hypersdk::hypercore::{SpotMarket, types::Side};
    /// # let market: SpotMarket = unimplemented!();
    /// // Example: round_by_side() provides directional rounding
    /// // let ask = market.round_by_side(Side::Ask, price, true);
    /// // let bid = market.round_by_side(Side::Bid, price, false);
    /// ```
    ///
    /// # See Also
    ///
    /// - [`PriceTick::round_by_side`]: Detailed explanation of rounding logic
    /// - [`round_price`](Self::round_price): Neutral rounding
    pub fn round_by_side(&self, side: Side, price: Decimal, conservative: bool) -> Option<Decimal> {
        self.table.round_by_side(side, price, conservative)
    }
}

impl PartialEq for SpotMarket {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
    }
}

impl Eq for SpotMarket {}

#[cfg(test)]
mod tick_tests {
    use rust_decimal::dec;

    use super::*;

    #[test]
    fn test_perp() {
        let prices = vec![
            (5, dec!(93231.23), dec!(1), dec!(93231)),
            (5, dec!(108_234.23), dec!(1), dec!(108_234)),
            (2, dec!(137.23025), dec!(0.01), dec!(137.23)),
            (2, dec!(99.98241), dec!(0.001), dec!(99.982)),
            (0, dec!(0.001234), dec!(0.000001), dec!(0.001234)),
            (0, dec!(0.051618), dec!(0.000001), dec!(0.051618)),
            (0, dec!(0.000829), dec!(0.000001), dec!(0.000829)),
        ];

        for (sz_decimals, price, expected_tick, expected_price) in prices {
            let table = PriceTick::for_perp(sz_decimals);
            let tick = table.tick_for(price);
            assert_eq!(
                tick,
                Some(expected_tick),
                "${}: expected tick {}, got {:?}",
                price,
                expected_tick,
                tick
            );

            let output_price = table.round(price).unwrap();
            assert_eq!(
                expected_price, output_price,
                "${}: expected price {}, got {}",
                price, expected_price, output_price
            );
        }
    }

    #[test]
    fn invalid_prices_return_none_instead_of_panicking() {
        // The documented contract is `None` for an invalid price. `Decimal::log10`
        // panics on both of these, so the guard has to come first.
        let perp = PriceTick::for_perp(0);
        assert_eq!(perp.tick_for(Decimal::ZERO), None);
        assert_eq!(perp.tick_for(dec!(-1)), None);
        assert_eq!(perp.tick_for(dec!(-0.5)), None);
        assert_eq!(perp.round(Decimal::ZERO), None);
        assert_eq!(perp.round(dec!(-1)), None);

        let spot = PriceTick::for_spot(0);
        assert_eq!(spot.tick_for(Decimal::ZERO), None);
        assert_eq!(spot.round(dec!(-1)), None);
    }

    #[test]
    fn sz_decimals_beyond_the_decimal_budget_return_none() {
        // 6 - 7 and 8 - 9 are negative, and `clamp(0, negative)` panics.
        assert_eq!(PriceTick::for_perp(7).tick_for(dec!(100)), None);
        assert_eq!(PriceTick::for_perp(8).tick_for(dec!(100)), None);
        assert_eq!(PriceTick::for_spot(9).tick_for(dec!(100)), None);
        assert_eq!(PriceTick::for_perp(7).round(dec!(100)), None);

        // The boundary itself still works: 6 - 6 and 8 - 8 are zero, a whole-number tick.
        assert_eq!(PriceTick::for_perp(6).tick_for(dec!(100)), Some(dec!(1)));
        assert_eq!(PriceTick::for_spot(8).tick_for(dec!(100)), Some(dec!(1)));
    }

    #[test]
    fn tick_finer_than_decimal_can_hold_returns_none() {
        // `Decimal` carries at most 28 decimal places, so a market that claims more
        // than that overflows `10^-max_decimals`. sz_decimals is negative here, which
        // is what it takes to push `max_decimals` past 28.
        let perp = PriceTick::for_perp(-23); // max_decimals = 29
        assert_eq!(perp.tick_for(Decimal::new(1, 28)), None);
        assert_eq!(perp.round(Decimal::new(1, 28)), None);

        let spot = PriceTick::for_spot(-21); // max_decimals = 29
        assert_eq!(spot.tick_for(Decimal::new(1, 28)), None);

        // 28 places is the last one that fits, and it still returns a tick.
        let widest = PriceTick::for_perp(-22); // max_decimals = 28
        assert_eq!(
            widest.tick_for(Decimal::new(1, 28)),
            Some(Decimal::new(1, 28))
        );

        // A market this wide only overflows for prices small enough to ask for the
        // extra places; ordinary prices are unaffected.
        assert_eq!(perp.tick_for(dec!(100)), Some(dec!(0.01)));
    }

    #[test]
    fn test_spot() {
        let prices = vec![
            (5, dec!(93231.23), dec!(1), dec!(93231)),
            (5, dec!(108_234.23), dec!(1), dec!(108_234)),
            (2, dec!(137.23025), dec!(0.01), dec!(137.23)),
            (2, dec!(99.98241), dec!(0.001), dec!(99.982)),
            (0, dec!(0.0000003315), dec!(0.00000001), dec!(0.00000033)),
            (2, dec!(0.00001501), dec!(0.000001), dec!(0.000015)),
            (0, dec!(0.9543309), dec!(0.00001), dec!(0.95433)),
            (2, dec!(15.9715981), dec!(0.001), dec!(15.972)),
        ];

        for (sz_decimals, price, expected_tick, expected_price) in prices {
            let table = PriceTick::for_spot(sz_decimals);
            let tick = table.tick_for(price);
            assert_eq!(
                tick,
                Some(expected_tick),
                "${}: expected tick {}, got {:?}",
                price,
                expected_tick,
                tick
            );

            let output_price = table.round(price).unwrap();
            assert_eq!(
                expected_price, output_price,
                "${}: expected price {}, got {}",
                price, expected_price, output_price
            );
        }
    }

    #[test]
    fn power_of_ten_prices_keep_five_sig_figs() {
        // Prices that are exact powers of ten exercise the difference
        // between ceil(log10) and floor(log10) + 1. The latter is the
        // documented algorithm; the former undercounts the integer digits
        // by one and yields a tick ten times too fine.
        let table = PriceTick::for_perp(0); // max_decimals = 6
        for (price, expected_tick) in [
            (dec!(1000), dec!(0.1)),
            (dec!(100), dec!(0.01)),
            (dec!(10), dec!(0.001)),
            (dec!(1), dec!(0.0001)),
        ] {
            assert_eq!(table.tick_for(price), Some(expected_tick), "{price}");
        }

        let spot = PriceTick::for_spot(0); // max_decimals = 8
        assert_eq!(spot.tick_for(dec!(1000)), Some(dec!(0.1)));
    }
}

/// Spot token on HyperCore.
///
/// Represents a token that can be traded on Hyperliquid's spot markets.
/// Tokens may be bridgeable to HyperEVM if they have an EVM contract address.
///
/// # EVM Bridging
///
/// Tokens with `evm_contract` set can be transferred between HyperCore and HyperEVM:
/// - Use `cross_chain_address` as the destination when transferring to EVM
/// - Use the HTTP client's `HttpClient::transfer_to_evm` method
///
/// # Example
///
/// ```no_run
/// # fn main() {
/// # #[cfg(feature = "http")]
/// # {
/// use hypersdk::hypercore;
///
/// # async fn example() -> anyhow::Result<()> {
/// let client = hypercore::mainnet();
/// let tokens = client.spot_tokens().await?;
///
/// for token in tokens {
///     if token.is_evm_linked() {
///         println!("{} is bridgeable to EVM at {:?}", token.name, token.evm_contract);
///     }
/// }
/// # Ok(())
/// # }
/// # }
/// # }
/// ```
#[derive(Debug, Clone, Serialize, Deserialize, derive_more::Display)]
#[display("{name}")]
pub struct SpotToken {
    /// Token name (e.g., "USDC", "BTC", "PURR")
    pub name: String,
    /// Token index in the spot token array
    pub index: u32,
    /// Unique token identifier in HyperCore
    pub token_id: B128,
    /// EVM contract address if the token is bridgeable
    ///
    /// `None` means the token only exists on HyperCore.
    pub evm_contract: Option<Address>,
    /// Cross-chain transfer address for bridging between HyperCore and HyperEVM.
    ///
    /// Use this address as the destination when transferring from Core to EVM.
    ///
    /// **Special case:** HYPE token has no `evm_contract` but has this field set.
    pub cross_chain_address: Option<Address>,
    /// Number of decimal places for sizes in HyperCore
    pub sz_decimals: i64,
    /// Number of decimal places used for wei representation
    pub wei_decimals: i64,
    /// Additional decimal places when represented on EVM.
    ///
    /// Total EVM decimals = `sz_decimals` + `evm_extra_decimals`.
    pub evm_extra_decimals: i64,
}

impl SpotToken {
    /// Converts a decimal amount to wei representation.
    ///
    /// Uses the token's total decimals (wei_decimals + evm_extra_decimals).
    ///
    /// # Example
    ///
    /// ```no_run
    /// # use hypersdk::hypercore::SpotToken;
    /// # let token: SpotToken = unimplemented!();
    /// // Example: to_wei() converts decimal to wei representation
    /// // let wei = token.to_wei(amount);
    /// ```
    #[must_use]
    pub fn to_wei(&self, size: Decimal) -> U256 {
        to_wei(size, (self.wei_decimals + self.evm_extra_decimals) as u32)
    }

    /// Converts wei representation to a decimal amount.
    ///
    /// Uses the token's total decimals (wei_decimals + evm_extra_decimals).
    ///
    /// # Example
    ///
    /// ```
    /// # use hypersdk::hypercore::SpotToken;
    /// # use hypersdk::{Address, Decimal, U256};
    /// # let token = SpotToken {
    /// #     name: "USDC".into(), index: 0, token_id: Default::default(),
    /// #     evm_contract: None, cross_chain_address: None,
    /// #     sz_decimals: 6, wei_decimals: 6, evm_extra_decimals: 12
    /// # };
    /// let wei = U256::from(100_500_000_000_000_000_000u128);
    /// let amount = token.from_wei(wei);
    /// ```
    #[must_use]
    pub fn from_wei(&self, size: U256) -> Decimal {
        from_wei(size, (self.wei_decimals + self.evm_extra_decimals) as u32)
    }

    /// Returns whether the token can be bridged to HyperEVM.
    ///
    /// Returns `true` if the token has an EVM contract address.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # fn main() {
    /// # #[cfg(feature = "http")]
    /// # {
    /// # use hypersdk::hypercore;
    /// # async fn example() -> anyhow::Result<()> {
    /// # let client = hypercore::mainnet();
    /// let tokens = client.spot_tokens().await?;
    /// let evm_tokens: Vec<_> = tokens.into_iter()
    ///     .filter(|t| t.is_evm_linked())
    ///     .collect();
    /// # Ok(())
    /// # }
    /// # }
    /// # }
    /// ```
    #[must_use]
    #[inline(always)]
    pub fn is_evm_linked(&self) -> bool {
        self.evm_contract.is_some()
    }

    /// Returns the total decimals for EVM representation.
    ///
    /// This is the sum of `sz_decimals` and `evm_extra_decimals`.
    #[must_use]
    #[inline(always)]
    pub fn total_evm_decimals(&self) -> i64 {
        self.sz_decimals + self.evm_extra_decimals
    }

    /// Returns the bridge address for cross-chain transfers.
    ///
    /// Returns `None` if the token cannot be bridged.
    #[must_use]
    #[inline(always)]
    pub fn bridge_address(&self) -> Option<Address> {
        self.cross_chain_address
    }
}

impl Hash for SpotToken {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.token_id.hash(state);
    }
}

impl PartialEq for SpotToken {
    fn eq(&self, other: &Self) -> bool {
        self.token_id == other.token_id
    }
}

impl Eq for SpotToken {}

/// One side of an outcome market.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OutcomeSideSpec {
    /// Side name (e.g., "Yes", "No")
    pub name: String,
}

/// Outcome market.
#[derive(Debug, Clone, Deserialize)]
#[serde(from = "RawOutcomeInfo")]
pub struct OutcomeInfo {
    /// Outcome ID
    pub outcome: u32,
    /// Market name (e.g., "Recurring")
    pub name: String,
    /// Market description or structured parameters
    pub description: String,
    /// The two sides of this outcome
    pub side_specs: Vec<OutcomeSideSpec>,
    /// Token the outcome is quoted and settled in (e.g., "USDC")
    pub quote_token: Option<String>,
    /// Venue of the HIP-4 deployer that listed the outcome (e.g., "out"). `None` for outcomes
    /// listed without one, such as the daily "Recurring" markets
    pub venue: Option<String>,
    /// The deployer fee scale for this outcome, if its deployer set one
    pub deployer_fee_scale: Option<Decimal>,
}

/// Groups multiple outcomes into a question.
#[derive(Debug, Clone)]
pub struct OutcomeQuestion {
    /// Question ID
    pub question: u32,
    /// Question name
    pub name: String,
    /// Question description
    pub description: String,
    /// Fallback outcome if no named outcome wins
    pub fallback_outcome: Option<u32>,
    /// Outcome IDs in this question
    pub named_outcomes: Vec<u32>,
    /// Already settled outcome IDs
    pub settled_named_outcomes: Vec<u32>,
}

/// Outcome market metadata from the `outcomeMeta` info endpoint.
#[derive(Debug, Clone)]
pub struct OutcomeMeta {
    pub outcomes: Vec<OutcomeInfo>,
    pub questions: Vec<OutcomeQuestion>,
}

/// How a HIP-4 outcome settled, from the `settledOutcome` info request.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettledOutcome {
    /// The outcome as it was listed
    pub spec: OutcomeInfo,
    /// Quote tokens paid per share of the first side. The second side receives
    /// `1 - settle_fraction`
    pub settle_fraction: Decimal,
    /// Settlement details from the deployer, such as `price:78212.4`, or `template`
    pub details: String,
    /// The question the outcome belongs to, if any
    pub question: Option<SettledOutcomeQuestion>,
}

/// The question a [`SettledOutcome`] belongs to.
#[derive(Debug, Clone, Deserialize)]
pub struct SettledOutcomeQuestion {
    /// Question ID, and whether the question has settled
    pub question: OutcomeQuestionState,
    /// Question name
    pub name: String,
    /// Question description
    pub description: String,
}

/// Whether a question has settled, as reported with a [`SettledOutcome`].
///
/// The outcomes of a question can settle one at a time, so a settled outcome can belong to a
/// question that is still active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutcomeQuestionState {
    /// The question is still open, sent as `{"active": <question>}`
    Active(u32),
    /// The question has settled, sent as `{"settled": <question>}`
    Settled(u32),
    /// Any other shape, kept as raw JSON so nothing is dropped
    Other(serde_json::Value),
}

impl<'de> Deserialize<'de> for OutcomeQuestionState {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        // Only an object with exactly one known key and a question ID is a known state.
        let known = value
            .as_object()
            .filter(|map| map.len() == 1)
            .and_then(|map| {
                let (state, question) = map.iter().next()?;
                let question = u32::try_from(question.as_u64()?).ok()?;
                match state.as_str() {
                    "active" => Some(Self::Active(question)),
                    "settled" => Some(Self::Settled(question)),
                    _ => None,
                }
            });
        Ok(known.unwrap_or(Self::Other(value)))
    }
}

impl PartialEq for OutcomeInfo {
    fn eq(&self, other: &Self) -> bool {
        self.outcome == other.outcome
    }
}

impl Eq for OutcomeInfo {}

impl Hash for OutcomeInfo {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.outcome.hash(state);
    }
}

impl PartialEq for OutcomeQuestion {
    fn eq(&self, other: &Self) -> bool {
        self.question == other.question
    }
}

impl Eq for OutcomeQuestion {}

impl Hash for OutcomeQuestion {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.question.hash(state);
    }
}

/// Parsed parameters for a recurring (automated) outcome event.
///
/// Recurring outcome descriptions follow the format:
/// ```text
/// class:priceBinary|underlying:BTC|expiry:20260428-0300|targetPrice:79133|period:1d
/// ```
///
/// Use [`std::str::FromStr::from_str`] to parse an [`OutcomeInfo::description`].
/// Non-recurring outcomes (free-text descriptions) will return `None`.
#[derive(Debug, Clone)]
pub struct RecurringEvent {
    /// The event class (e.g., "priceBinary")
    pub class: String,
    /// The underlying asset symbol (e.g., "BTC", "HYPE")
    pub underlying: String,
    /// Expiry in ISO-ish format (e.g., "20260428-0300")
    pub expiry: String,
    /// Target price as a string (e.g., "79133", "32.98")
    pub target_price: Decimal,
    /// Recurrence period (e.g., "1d", "15m")
    pub period: String,
}

impl PartialEq for RecurringEvent {
    fn eq(&self, other: &Self) -> bool {
        self.class == other.class
            && self.underlying == other.underlying
            && self.expiry == other.expiry
            && self.target_price == other.target_price
            && self.period == other.period
    }
}

impl Eq for RecurringEvent {}

impl Hash for RecurringEvent {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // Decimal does not implement Hash, so we hash its normalized string
        // representation. `normalized()` ensures trailing zeros are stripped
        // so that equal decimals always produce the same hash.
        self.class.hash(state);
        self.underlying.hash(state);
        self.expiry.hash(state);
        self.target_price.normalize().to_string().hash(state);
        self.period.hash(state);
    }
}

impl std::str::FromStr for RecurringEvent {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut map = std::collections::HashMap::new();
        for part in s.split('|') {
            let (key, value) = part
                .split_once(':')
                .context("missing ':' in key:value pair")?;
            map.insert(key.to_string(), value.to_string());
        }
        Ok(RecurringEvent {
            class: map.remove("class").context("missing 'class'")?,
            underlying: map.remove("underlying").context("missing 'underlying'")?,
            expiry: map.remove("expiry").context("missing 'expiry'")?,
            target_price: map
                .remove("targetPrice")
                .context("missing 'targetPrice'")?
                .parse()
                .context("invalid targetPrice")?,
            period: map.remove("period").context("missing 'period'")?,
        })
    }
}

#[cfg(feature = "http")]
async fn raw_spot_markets(
    core_url: impl IntoUrl,
    client: reqwest::Client,
) -> anyhow::Result<SpotTokens> {
    let mut url = core_url.into_url()?;
    url.set_path("/info");
    let resp = client.post(url).json(&InfoRequest::SpotMeta).send().await?;
    Ok(resp.json().await?)
}

/// Fetches all available spot tokens from HyperCore.
///
/// Returns a list of all tokens that can be traded on spot markets.
///
/// # Example
///
/// ```no_run
/// # fn main() {
/// # #[cfg(feature = "http")]
/// # {
/// use hypersdk::hypercore;
///
/// # async fn example() -> anyhow::Result<()> {
/// let url = hypercore::mainnet_url();
/// let client = reqwest::Client::new();
/// let tokens = hypercore::spot_tokens(url, client).await?;
///
/// for token in tokens {
///     println!("{}: {} decimals", token.name, token.sz_decimals);
/// }
/// # Ok(())
/// # }
/// # }
/// # }
/// ```
#[cfg(feature = "http")]
pub async fn spot_tokens(
    core_url: impl IntoUrl,
    client: reqwest::Client,
) -> anyhow::Result<Vec<SpotToken>> {
    let data = raw_spot_markets(core_url, client).await?;

    let spot_tokens: Vec<_> = data.tokens.iter().cloned().map(SpotToken::from).collect();
    Ok(spot_tokens)
}

/// Fetches all available spot trading markets from HyperCore.
///
/// Returns a list of all spot trading pairs with their associated tokens and price tick tables.
///
/// # Example
///
/// ```no_run
/// # fn main() {
/// # #[cfg(feature = "http")]
/// # {
/// use hypersdk::hypercore;
///
/// # async fn example() -> anyhow::Result<()> {
/// let url = hypercore::mainnet_url();
/// let client = reqwest::Client::new();
/// let markets = hypercore::spot_markets(url, client).await?;
///
/// for market in markets {
///     println!("{}: {} / {}", market.name, market.tokens[0].name, market.tokens[1].name);
/// }
/// # Ok(())
/// # }
/// # }
/// # }
/// ```
#[cfg(feature = "http")]
pub async fn spot_markets(
    core_url: impl IntoUrl,
    client: reqwest::Client,
) -> anyhow::Result<Vec<SpotMarket>> {
    let data = raw_spot_markets(core_url, client).await?;
    let mut markets = Vec::with_capacity(data.universe.len());

    let spot_tokens: Vec<_> = data.tokens.iter().cloned().map(SpotToken::from).collect();

    for item in data.universe {
        // Match by the token's `index` field, NOT its position in the `tokens`
        // array. HyperCore's token indices are not contiguous (delistings /
        // reindexing leave gaps), so position-based lookup panics/errors once a
        // universe market references a token whose index exceeds the array length
        // (e.g. mainnet market `@367` -> base token index 479 in a 464-entry array).
        let base = spot_tokens
            .iter()
            .find(|t| t.index == item.tokens[0])
            .context("base token index not found")?;
        let quote = spot_tokens
            .iter()
            .find(|t| t.index == item.tokens[1])
            .context("quote token index not found")?;

        markets.push(SpotMarket {
            name: item.name,
            index: 10_000 + item.index,
            tokens: [base.clone(), quote.clone()],
            table: PriceTick::for_spot(base.sz_decimals),
        });
    }

    Ok(markets)
}

/// Fetches all available perpetual futures DEXes from HyperCore.
///
/// Returns a list of all DEXes that offer perpetual futures trading.
/// This is a standalone function that can be used without creating a client instance.
///
/// # Parameters
///
/// - `core_url`: The HyperCore API URL (use [`mainnet_url()`] or [`testnet_url()`])
/// - `client`: The HTTP client to use for the request
///
/// # Example
///
/// ```no_run
/// # fn main() {
/// # #[cfg(feature = "http")]
/// # {
/// use hypersdk::hypercore;
///
/// # async fn example() -> anyhow::Result<()> {
/// let url = hypercore::mainnet_url();
/// let client = reqwest::Client::new();
/// let dexes = hypercore::perp_dexes(url, client).await?;
///
/// for dex in dexes {
///     println!("DEX: {}", dex.name());
/// }
/// # Ok(())
/// # }
/// # }
/// # }
/// ```
#[cfg(feature = "http")]
pub async fn perp_dexes(
    core_url: impl IntoUrl,
    client: reqwest::Client,
) -> anyhow::Result<Vec<Dex>> {
    let mut url = core_url.into_url()?;
    url.set_path("/info");

    let resp = client
        .post(url)
        .json(&InfoRequest::PerpDexs)
        .send()
        .await
        .context("info")?;

    let dexes: Vec<Option<PerpDex>> = resp.json().await?;
    let dex_list = dexes
        .into_iter()
        .enumerate()
        .filter_map(|(index, dex)| {
            dex.map(|dex| Dex {
                name: dex.name,
                index,
            })
        })
        .collect();

    Ok(dex_list)
}

/// Misspelled alias of [`perp_dexes`].
#[deprecated(since = "0.2.9", note = "use perp_dexes instead")]
#[cfg(feature = "http")]
pub async fn perp_dexs(
    core_url: impl IntoUrl,
    client: reqwest::Client,
) -> anyhow::Result<Vec<Dex>> {
    perp_dexes(core_url, client).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg(feature = "http")]
struct PerpDex {
    name: String,
}

/// Fetches all available perpetual futures markets from HyperCore.
///
/// Returns a list of all perpetual contracts with leverage, collateral, and margin information.
#[cfg(feature = "http")]
pub async fn perp_markets(
    core_url: impl IntoUrl,
    client: reqwest::Client,
    dex: Option<Dex>,
) -> anyhow::Result<Vec<PerpMarket>> {
    let mut url = core_url.into_url()?;
    url.set_path("/info");

    // get it to gather the collateral token
    let spot = raw_spot_markets(url.clone(), client.clone()).await?;
    let resp = client
        .post(url)
        .json(&InfoRequest::Meta {
            dex: dex.as_ref().map(|dex| dex.name.clone()),
        })
        .send()
        .await
        .context("meta")?;
    let data: PerpTokens = resp.json().await?;
    let collateral = collateral_token(&spot.tokens, data.collateral_token)?;
    let dex_index = dex.as_ref().map(|dex| dex.index).unwrap_or_default();

    let perps = data
        .universe
        .into_iter()
        .enumerate()
        .map(|(index, perp)| {
            // https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/asset-ids
            let index = 100_000 * usize::from(dex.is_some()) + dex_index * 10_000 + index;
            PerpMarket {
                name: perp.name,
                index,
                max_leverage: perp.max_leverage,
                sz_decimals: perp.sz_decimals,
                collateral: collateral.clone(),
                isolated_margin: perp.only_isolated,
                margin_mode: perp.margin_mode,
                deployer_fee_scale: perp.deployer_fee_scale,
                growth_mode: perp.growth_mode,
                aligned_quote_token: perp.aligned_quote_token,
                delisted: perp.delisted,
                table: PriceTick::for_perp(perp.sz_decimals),
            }
        })
        .collect();

    Ok(perps)
}

/// Resolves the `collateralToken` of a perp dex.
///
/// It is the token's `index` field, not its position in the `tokens` array. Token indices
/// have gaps, so the two only agree for the tokens listed before the first gap.
#[cfg(feature = "http")]
fn collateral_token(tokens: &[Token], index: usize) -> anyhow::Result<SpotToken> {
    let token = tokens
        .iter()
        .find(|token| token.index == index)
        .context("collateral token index not found")?;
    Ok(SpotToken::from(token.clone()))
}

/// Fetches outcome market metadata from HyperCore.
#[cfg(feature = "http")]
pub async fn outcome_meta(
    core_url: impl IntoUrl,
    client: reqwest::Client,
) -> anyhow::Result<OutcomeMeta> {
    let mut url = core_url.into_url()?;
    url.set_path("/info");

    let resp = client
        .post(url)
        .json(&InfoRequest::OutcomeMeta)
        .send()
        .await
        .context("info")?;

    let raw: RawOutcomeMeta = resp.json().await?;

    Ok(OutcomeMeta {
        outcomes: raw.outcomes.into_iter().map(OutcomeInfo::from).collect(),
        questions: raw
            .questions
            .into_iter()
            .map(|q| OutcomeQuestion {
                question: q.question,
                name: q.name,
                description: q.description,
                fallback_outcome: q.fallback_outcome,
                named_outcomes: q.named_outcomes,
                settled_named_outcomes: q.settled_named_outcomes,
            })
            .collect(),
    })
}

/// Fetch all outcome markets, returning one [`OutcomeMarket`] per side.
///
/// The market index is `100_000_000 + outcome * 10 + side_index`, where `side_index` is the
/// side's position in [`OutcomeInfo::side_specs`].
#[cfg(feature = "http")]
pub async fn outcomes(
    core_url: impl IntoUrl,
    client: reqwest::Client,
) -> anyhow::Result<Vec<OutcomeMarket>> {
    let meta = outcome_meta(core_url, client).await?;
    Ok(outcome_markets(&meta))
}

/// Returns one [`OutcomeMarket`] per side of every outcome in `meta`.
///
/// Sides are indexed by position, not by name: template outcomes name their sides
/// `template:Yes` and `template:No`, or after the participants.
#[cfg(any(feature = "http", test))]
fn outcome_markets(meta: &OutcomeMeta) -> Vec<OutcomeMarket> {
    let mut result = Vec::new();
    for o in &meta.outcomes {
        for (side_index, side) in o.side_specs.iter().enumerate() {
            let market = 100_000_000 + (o.outcome as usize) * 10 + side_index;
            result.push(OutcomeMarket {
                info: o.clone(),
                side: side.name.clone(),
                market,
            });
        }
    }

    result
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg(any(feature = "http", test))]
struct RawOutcomeMeta {
    #[serde(default)]
    outcomes: Vec<RawOutcomeInfo>,
    #[serde(default)]
    questions: Vec<RawOutcomeQuestion>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawOutcomeInfo {
    outcome: u32,
    name: String,
    description: String,
    side_specs: Vec<RawOutcomeSideSpec>,
    quote_token: Option<String>,
    venue: Option<String>,
    #[serde(default, with = "rust_decimal::serde::str_option")]
    deployer_fee_scale: Option<Decimal>,
}

impl From<RawOutcomeInfo> for OutcomeInfo {
    fn from(raw: RawOutcomeInfo) -> Self {
        Self {
            outcome: raw.outcome,
            name: raw.name,
            description: raw.description,
            side_specs: raw
                .side_specs
                .into_iter()
                .map(|s| OutcomeSideSpec { name: s.name })
                .collect(),
            quote_token: raw.quote_token,
            venue: raw.venue,
            deployer_fee_scale: raw.deployer_fee_scale,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawOutcomeSideSpec {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg(any(feature = "http", test))]
struct RawOutcomeQuestion {
    question: u32,
    name: String,
    description: String,
    fallback_outcome: Option<u32>,
    #[serde(default)]
    named_outcomes: Vec<u32>,
    #[serde(default)]
    settled_named_outcomes: Vec<u32>,
}

/// Generates an EVM transfer address for cross-chain transfers.
///
/// Creates addresses in the format `0x20000000000000000000000000000000000000XX`
/// where XX is the token index, used for transferring tokens from HyperCore to HyperEVM.
fn generate_evm_transfer_address(index: usize) -> Address {
    // Base address: 0x2000000000000000000000000000000000000000
    // The 0x20 prefix identifies these as cross-chain transfer addresses
    let base = U256::from(0x20) << 152; // Shift 0x20 to the first byte (19 bytes * 8 bits = 152)
    let addr: U256 = base + U256::from(index);
    let bytes = addr.to_be_bytes::<32>();
    Address::from_slice(&bytes[12..]) // Take last 20 bytes for Address
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg(feature = "http")]
struct PerpTokens {
    universe: Vec<PerpUniverseItem>,
    collateral_token: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg(feature = "http")]
struct PerpUniverseItem {
    name: String,
    max_leverage: u64,
    #[serde(default)]
    only_isolated: bool,
    margin_mode: Option<MarginMode>,
    sz_decimals: i64,
    #[serde(default, with = "rust_decimal::serde::str_option")]
    deployer_fee_scale: Option<Decimal>,
    #[serde(default, deserialize_with = "deserialize_growth_mode")]
    growth_mode: bool,
    #[serde(default, alias = "isAlignedQuoteToken", alias = "isQuoteTokenAligned")]
    aligned_quote_token: bool,
    #[serde(default, alias = "isDelisted")]
    delisted: bool,
    // margin_table_id: u64,
}

#[cfg(feature = "http")]
fn deserialize_growth_mode<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let s = String::deserialize(deserializer)?;
    match s.as_str() {
        "enabled" => Ok(true),
        "disabled" => Ok(false),
        _ => Err(serde::de::Error::custom(format!(
            "invalid growth_mode value: {}",
            s
        ))),
    }
}

/// Margin mode for a perpetual market.
///
/// Determines how margin is managed across positions.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MarginMode {
    /// Strict isolated margin — position can only use its allocated margin.
    StrictIsolated,
    /// No cross-margin — position uses isolated margin but with different risk parameters.
    NoCross,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg(feature = "http")]
struct SpotTokens {
    universe: Vec<SpotUniverseItem>,
    tokens: Vec<Token>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg(feature = "http")]
struct SpotUniverseItem {
    // base and quote
    tokens: [u32; 2],
    name: String,
    index: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Token {
    name: String,
    index: usize,
    token_id: B128,
    sz_decimals: i64,
    wei_decimals: i64,
    evm_contract: Option<EvmContract>,
}

impl From<Token> for SpotToken {
    fn from(token: Token) -> Self {
        let (evm_contract, cross_chain_address, evm_extra_decimals) =
            if let Some(contract) = token.evm_contract {
                (
                    Some(if token.name == "USDC" {
                        // map it to the contract in EVM
                        USDC_CONTRACT_IN_EVM
                    } else {
                        contract.address
                    }),
                    Some(generate_evm_transfer_address(token.index)),
                    contract.evm_extra_wei_decimals,
                )
            } else if token.name == "HYPE" {
                // map it to WHYPE
                (
                    Some(Address::repeat_byte(85)),
                    Some(Address::repeat_byte(34)),
                    10,
                )
            } else {
                (None, None, 0)
            };

        Self {
            name: token.name.clone(),
            token_id: token.token_id,
            index: token.index as u32,
            evm_contract,
            evm_extra_decimals,
            wei_decimals: token.wei_decimals,
            cross_chain_address: if token.name == "HYPE" {
                Some(Address::repeat_byte(34))
            } else {
                cross_chain_address
            },
            sz_decimals: token.sz_decimals,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
struct EvmContract {
    address: Address,
    evm_extra_wei_decimals: i64,
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, thread};

    #[cfg(feature = "http")]
    use std::collections::{HashMap, HashSet};

    #[cfg(feature = "http")]
    use alloy::primitives::address;

    use super::*;
    #[cfg(feature = "http")]
    use crate::hypercore;

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn test_spot_markets() {
        let client = reqwest::Client::new();
        let markets = spot_markets("https://api.hyperliquid.xyz", client)
            .await
            .unwrap();
        assert!(!markets.is_empty());
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn test_evm_send_addresses() {
        let expected_addresses = HashMap::from([
            // PURR
            (
                "PURR/USDC",
                address!("0x2000000000000000000000000000000000000001"),
            ),
            // HFUN
            ("@1", address!("0x2000000000000000000000000000000000000002")),
            // USDT0
            (
                "@166",
                address!("0x200000000000000000000000000000000000010C"),
            ),
            // JEFF
            ("@4", address!("0x2000000000000000000000000000000000000005")),
            // HYPE
            (
                "@107",
                address!("0x2222222222222222222222222222222222222222"),
            ),
            // kHYPE
            (
                "@250",
                address!("0x2000000000000000000000000000000000000079"),
            ),
            // UBTC
            (
                "@142",
                address!("0x20000000000000000000000000000000000000c5"),
            ),
        ]);
        let spot = hypercore::spot_markets(mainnet_url(), reqwest::Client::new())
            .await
            .unwrap();
        for (key, value) in expected_addresses {
            let market = spot.iter().find(|market| market.name == key).unwrap();
            let address = market.tokens[0].cross_chain_address.unwrap();
            assert_eq!(address, value, "unexpected {address} <> {value}");
        }
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn test_http_clearinghouse_state() {
        let client = hypercore::mainnet();
        // Use a known address with positions (Hyperliquid vault)
        let user = address!("0x162cc7c861ebd0c06b3d72319201150482518185");
        let state = client.clearinghouse_state(user, None).await.unwrap();

        // Verify structure is returned correctly
        assert!(state.time > 0);
        // Account should have some value
        assert!(state.margin_summary.account_value >= rust_decimal::Decimal::ZERO);
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn test_http_user_balances() {
        let client = hypercore::mainnet();
        let user = address!("0xdfc24b077bc1425ad1dea75bcb6f8158e10df303");
        // Should return a list (possibly empty) without error
        let _balances = client.user_balances(user).await.unwrap();
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn test_http_user_fees() {
        let client = hypercore::mainnet();
        let user = address!("0xdfc24b077bc1425ad1dea75bcb6f8158e10df303");
        // Smoke test: endpoint should deserialize successfully.
        let _fees = client.user_fees(user).await.unwrap();
    }

    /// The undocumented info requests whose responses this SDK models rather than returning
    /// as raw JSON. A shape change here is a deserialization failure, which the
    /// `info_requests_are_still_answered` audit cannot see: it parses everything as
    /// `serde_json::Value`.
    #[cfg(feature = "http")]
    #[tokio::test]
    async fn test_http_undocumented_typed_responses() {
        let client = hypercore::mainnet();
        let user = address!("0xdfc24b077bc1425ad1dea75bcb6f8158e10df303");

        let status = client.exchange_status().await.unwrap();
        assert!(status.time > 0);

        let _legal = client.legal_check(user).await.unwrap();
        let _routing = client.usdc_routing().await.unwrap();
        let _check = client.pre_transfer_check(user, user).await.unwrap();
        let _vip = client.is_vip(user).await.unwrap();

        let table = client.margin_table(50).await.unwrap();
        assert!(!table.margin_tiers.is_empty());

        let ntls = client.max_market_order_ntls().await.unwrap();
        assert!(!ntls.is_empty());

        let trades = client.recent_trades("BTC".to_string()).await.unwrap();
        assert!(!trades.is_empty());

        let ips = client.gossip_root_ips().await.unwrap();
        assert!(!ips.is_empty());

        let fundings = client.predicted_fundings().await.unwrap();
        assert!(!fundings.is_empty());
        // A coin absent from a venue comes back as null, which is why the venue payload is
        // optional. Asserting one is present keeps the Option from being reverted.
        assert!(
            fundings
                .iter()
                .any(|(_, venues)| venues.iter().any(|(_, predicted)| predicted.is_none()))
        );

        // Outcome 9 is a named outcome of an early BTC price-bucket question, settled at 0.
        let settled = client.settled_outcome(9).await.unwrap().unwrap();
        assert_eq!(settled.spec.outcome, 9);
        assert!(settled.question.is_some());
        // An outcome that has not settled, or does not exist, comes back as null.
        assert!(client.settled_outcome(999_999_999).await.unwrap().is_none());
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn test_http_all_mids() {
        let client = hypercore::mainnet();
        let mids = client.all_mids(None).await.unwrap();

        // Should have prices for major markets
        assert!(mids.contains_key("BTC"));
        assert!(mids.contains_key("ETH"));
        assert!(*mids.get("BTC").unwrap() > rust_decimal::Decimal::ZERO);
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn test_http_open_orders() {
        let client = hypercore::mainnet();
        let user = address!("0xdfc24b077bc1425ad1dea75bcb6f8158e10df303");
        // Should return a list (possibly empty) without error
        let _orders = client.open_orders(user, None).await.unwrap();
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn test_http_perps() {
        let client = hypercore::mainnet();
        let perps = client.perps().await.unwrap();

        // Should have major markets
        assert!(!perps.is_empty());
        assert!(perps.iter().any(|m| m.name == "BTC"));
        assert!(perps.iter().any(|m| m.name == "ETH"));
    }

    /// Answers `/info` from fixtures, one request per connection.
    #[cfg(feature = "http")]
    async fn serve_info(
        listener: tokio::net::TcpListener,
        spot_meta: &'static str,
        meta: &'static str,
        sub_accounts: &'static str,
    ) {
        serve_info_fixtures(
            listener,
            vec![
                ("spotMeta", spot_meta),
                ("meta", meta),
                ("subAccounts", sub_accounts),
            ],
        )
        .await
    }

    /// Answers `/info` with the payload listed for the request's `type`, one request per
    /// connection.
    #[cfg(feature = "http")]
    async fn serve_info_fixtures(
        listener: tokio::net::TcpListener,
        fixtures: Vec<(&'static str, &'static str)>,
    ) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut chunk = [0; 1024];
            let body = loop {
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
                    break body.to_owned();
                }
            };
            let request: serde_json::Value = serde_json::from_str(&body).unwrap();
            let kind = request["type"].as_str();
            let payload = fixtures
                .iter()
                .find(|(name, _)| Some(*name) == kind)
                .map(|(_, payload)| *payload)
                .unwrap_or_else(|| panic!("unexpected info request: {kind:?}"));
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn perp_markets_match_the_collateral_token_by_index() {
        // Token indices have gaps. `collateralToken: 1` is USDX, while position 1 of the
        // array holds PURR, so indexing the array would silently return the wrong token.
        let spot_meta = r#"{
            "universe": [],
            "tokens": [
                {
                    "name": "USDC",
                    "szDecimals": 8,
                    "weiDecimals": 8,
                    "index": 0,
                    "tokenId": "0x6d1e7cde53ba9467b783cb7c530ce054",
                    "isCanonical": true,
                    "evmContract": null,
                    "fullName": null
                },
                {
                    "name": "PURR",
                    "szDecimals": 0,
                    "weiDecimals": 5,
                    "index": 7,
                    "tokenId": "0xc1fb593aeffbeb02f85e0308e9956a90",
                    "isCanonical": true,
                    "evmContract": null,
                    "fullName": null
                },
                {
                    "name": "USDX",
                    "szDecimals": 2,
                    "weiDecimals": 8,
                    "index": 1,
                    "tokenId": "0x8b36c9269f2331c61c83e15884b5835a",
                    "isCanonical": false,
                    "evmContract": null,
                    "fullName": null
                }
            ]
        }"#;
        let meta = r#"{
            "universe": [{ "name": "BTC", "szDecimals": 5, "maxLeverage": 40 }],
            "collateralToken": 1
        }"#;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(serve_info(listener, spot_meta, meta, "null"));

        let markets = perp_markets(url, reqwest::Client::new(), None)
            .await
            .unwrap();

        assert_eq!(markets.len(), 1);
        assert_eq!(markets[0].collateral.index, 1);
        assert_eq!(markets[0].collateral.name, "USDX");
    }

    #[cfg(feature = "http")]
    async fn serve_outcome_meta(payload: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(serve_info_fixtures(
            listener,
            vec![("outcomeMeta", payload)],
        ));
        url
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn outcome_meta_parses_optional_and_missing_fields() {
        let full = r#"{
            "outcomes": [
                {
                    "outcome": 1472,
                    "name": "template fallback",
                    "description": "other",
                    "sideSpecs": [{"name": "Yes"}, {"name": "No"}],
                    "quoteToken": "USDC",
                    "venue": "out",
                    "deployerFeeScale": "0.25",
                    "unknownField": 1
                },
                {
                    "outcome": 3,
                    "name": "Recurring",
                    "description": "class:priceBinary|underlying:BTC|expiry:20260506-0600|targetPrice:80930|period:1d",
                    "sideSpecs": []
                }
            ],
            "questions": [
                {
                    "question": 1,
                    "name": "What will Hypurr eat?",
                    "description": "Food journal.",
                    "fallbackOutcome": 13,
                    "namedOutcomes": [10, 11],
                    "settledNamedOutcomes": [10]
                },
                {
                    "question": 2,
                    "name": "Bare",
                    "description": ""
                }
            ]
        }"#;

        let url = serve_outcome_meta(full).await;
        let meta = outcome_meta(url, reqwest::Client::new()).await.unwrap();

        assert_eq!(meta.outcomes.len(), 2);
        let first = &meta.outcomes[0];
        assert_eq!(first.outcome, 1472);
        assert_eq!(first.name, "template fallback");
        assert_eq!(first.description, "other");
        assert_eq!(
            first.side_specs,
            [
                OutcomeSideSpec { name: "Yes".into() },
                OutcomeSideSpec { name: "No".into() },
            ]
        );
        assert_eq!(first.quote_token.as_deref(), Some("USDC"));
        assert_eq!(first.venue.as_deref(), Some("out"));
        assert_eq!(first.deployer_fee_scale, Some(Decimal::new(25, 2)));
        let second = &meta.outcomes[1];
        assert_eq!(second.outcome, 3);
        assert!(second.side_specs.is_empty());
        assert_eq!(second.quote_token, None);
        assert_eq!(second.venue, None);
        assert_eq!(second.deployer_fee_scale, None);

        assert_eq!(meta.questions.len(), 2);
        let first = &meta.questions[0];
        assert_eq!(first.question, 1);
        assert_eq!(first.name, "What will Hypurr eat?");
        assert_eq!(first.description, "Food journal.");
        assert_eq!(first.fallback_outcome, Some(13));
        assert_eq!(first.named_outcomes, [10, 11]);
        assert_eq!(first.settled_named_outcomes, [10]);
        let second = &meta.questions[1];
        assert_eq!(second.question, 2);
        assert_eq!(second.name, "Bare");
        assert_eq!(second.description, "");
        assert_eq!(second.fallback_outcome, None);
        assert!(second.named_outcomes.is_empty());
        assert!(second.settled_named_outcomes.is_empty());

        // Both top-level lists default to empty when the response leaves them out.
        let url = serve_outcome_meta("{}").await;
        let meta = outcome_meta(url, reqwest::Client::new()).await.unwrap();
        assert!(meta.outcomes.is_empty());
        assert!(meta.questions.is_empty());

        // `sideSpecs` is required on every outcome.
        let url =
            serve_outcome_meta(r#"{"outcomes": [{"outcome": 1, "name": "", "description": ""}]}"#)
                .await;
        assert!(outcome_meta(url, reqwest::Client::new()).await.is_err());
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn subaccounts_is_empty_when_the_exchange_answers_null() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        // What the exchange answers for a user with no subaccounts.
        tokio::spawn(serve_info(listener, "", "", "null"));

        let client = hypercore::mainnet().with_url(url.parse().unwrap());
        let user = address!("0xdfc24b077bc1425ad1dea75bcb6f8158e10df303");

        assert!(client.subaccounts(user).await.unwrap().is_empty());
    }

    #[test]
    fn multi_sig_config_is_none_for_a_normal_account() {
        // What the exchange answers for an account that is not a multisig.
        let config: Option<types::MultiSigConfig> = serde_json::from_str("null").unwrap();
        assert!(config.is_none());

        let config: Option<types::MultiSigConfig> = serde_json::from_str(
            r#"{"authorizedUsers":["0xdfc24b077bc1425ad1dea75bcb6f8158e10df303"],"threshold":1}"#,
        )
        .unwrap();
        assert_eq!(config.unwrap().threshold, 1);
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn subaccounts_returns_the_subaccounts_the_exchange_lists() {
        let sub_accounts = r#"[
            {
                "name": "test",
                "subAccountUser": "0x0000000000000000000000000000000000000002",
                "master": "0x0000000000000000000000000000000000000001",
                "clearinghouseState": {
                    "marginSummary": {
                        "accountValue": "0.0",
                        "totalNtlPos": "0.0",
                        "totalRawUsd": "0.0",
                        "totalMarginUsed": "0.0"
                    },
                    "crossMarginSummary": {
                        "accountValue": "0.0",
                        "totalNtlPos": "0.0",
                        "totalRawUsd": "0.0",
                        "totalMarginUsed": "0.0"
                    },
                    "crossMaintenanceMarginUsed": "0.0",
                    "withdrawable": "0.0",
                    "assetPositions": [],
                    "time": 0
                },
                "spotState": { "balances": [] }
            }
        ]"#;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(serve_info(listener, "", "", sub_accounts));

        let client = hypercore::mainnet().with_url(url.parse().unwrap());
        let master = address!("0x0000000000000000000000000000000000000001");

        let subaccounts = client.subaccounts(master).await.unwrap();
        assert_eq!(subaccounts.len(), 1);
        assert_eq!(subaccounts[0].name, "test");
        assert_eq!(
            subaccounts[0].sub_account_user,
            address!("0x0000000000000000000000000000000000000002")
        );
        assert_eq!(subaccounts[0].master, master);
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn test_http_perp_dex_details() {
        for client in [hypercore::mainnet(), hypercore::testnet()] {
            let details = client.perp_dex_details().await.unwrap();
            let dexes = client.perp_dexes().await.unwrap();
            assert!(!details.is_empty());

            // HIP-3 asset IDs are derived from the index, so both methods must agree on it.
            assert_eq!(details.len(), dexes.len());
            for (detail, dex) in details.iter().zip(&dexes) {
                assert_eq!(
                    (detail.name.as_str(), detail.index),
                    (dex.name(), dex.index())
                );
            }
        }
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn test_http_user_star_state() {
        let client = hypercore::testnet();

        // A user no venue has approved gets an empty list.
        let none = client.user_star_state(Address::ZERO).await.unwrap();
        assert!(none.dex_to_state.is_empty());

        // Traders on HIP-3* venues have non-empty states, which exercises the flags shape.
        let star_dexes = client
            .perp_dex_details()
            .await
            .unwrap()
            .into_iter()
            .filter(|dex| {
                dex.sub_deployers.iter().any(|grant| {
                    matches!(
                        grant.permission,
                        hypercore::SubDeployerPermission::Hip3Star { .. }
                    )
                })
            });
        for dex in star_dexes {
            for market in client
                .perps_from(dex.dex())
                .await
                .unwrap()
                .into_iter()
                .take(2)
            {
                for trade in client
                    .recent_trades(market.name)
                    .await
                    .unwrap()
                    .iter()
                    .take(3)
                {
                    for user in trade.users {
                        client.user_star_state(user).await.unwrap();
                    }
                }
            }
        }
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn test_http_spot() {
        let client = hypercore::mainnet();
        let spots = client.spot().await.unwrap();

        // Should have spot markets
        assert!(!spots.is_empty());
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn test_http_delisted_markets() {
        let exp = [
            (0, "BTC", false),
            (1, "ETH", false),
            (3, "MATIC", true),
            (5, "SOL", false),
            (30, "MKR", true),
            (66, "TON", true),
        ];

        let client = hypercore::mainnet();
        let perps = client.perps().await.unwrap();

        for (index, name, delisted) in exp {
            let market = perps.get(index).unwrap();
            assert_eq!(market.index, index);
            assert_eq!(market.name, name);
            assert_eq!(market.delisted, delisted);
        }
    }

    #[test]
    fn test_nonce_handler_uniqueness_single_thread() {
        let handler = NonceHandler::default();
        let mut nonces = std::collections::HashSet::new();

        for _ in 0..10_000 {
            let nonce = handler.next();
            assert!(nonces.insert(nonce), "Duplicate nonce detected: {nonce}");
        }
    }

    #[test]
    fn test_nonce_handler_uniqueness_concurrent() {
        let handler = Arc::new(NonceHandler::default());
        let num_threads = 32;
        let nonces_per_thread = 1_000_000;

        let barrier = Arc::new(std::sync::Barrier::new(num_threads));

        let handles: Vec<_> = (0..num_threads)
            .map(|_| {
                let handler = Arc::clone(&handler);
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || {
                    barrier.wait();
                    let mut nonces = Vec::with_capacity(nonces_per_thread);
                    for _ in 0..nonces_per_thread {
                        nonces.push(handler.next());
                    }
                    nonces
                })
            })
            .collect();

        let mut all_nonces = std::collections::HashSet::new();
        for handle in handles {
            let nonces = handle.join().unwrap();
            for nonce in nonces {
                assert!(
                    all_nonces.insert(nonce),
                    "Duplicate nonce detected in concurrent test: {nonce}"
                );
            }
        }

        assert_eq!(all_nonces.len(), num_threads * nonces_per_thread);
    }

    #[test]
    fn test_nonce_handler_stale_nonce_race_condition() {
        // This test specifically targets the race condition when nonce falls behind.
        // We simulate this by creating a handler with an artificially old nonce.
        use std::sync::atomic::Ordering;

        let handler = Arc::new(NonceHandler::default());

        // Set nonce to a value far in the past to trigger the reset branch
        let old_nonce = 1000u64;
        handler.nonce.store(old_nonce, Ordering::SeqCst);

        let num_threads = 16;
        let nonces_per_thread = 1000;

        // Use a barrier to ensure all threads start at roughly the same time
        let barrier = Arc::new(std::sync::Barrier::new(num_threads));

        let handles: Vec<_> = (0..num_threads)
            .map(|_| {
                let handler = Arc::clone(&handler);
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || {
                    barrier.wait();
                    let mut nonces = Vec::with_capacity(nonces_per_thread);
                    for _ in 0..nonces_per_thread {
                        nonces.push(handler.next());
                    }
                    nonces
                })
            })
            .collect();

        let mut all_nonces = std::collections::HashSet::new();
        let mut duplicates = Vec::new();

        for handle in handles {
            let nonces = handle.join().unwrap();
            for nonce in nonces {
                if !all_nonces.insert(nonce) {
                    duplicates.push(nonce);
                }
            }
        }

        assert!(
            duplicates.is_empty(),
            "Found {} duplicate nonces when triggering stale nonce reset: {:?}",
            duplicates.len(),
            &duplicates[..duplicates.len().min(10)]
        );
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn test_http_outcome_meta_mainnet() {
        let client = hypercore::mainnet();
        let meta = client.outcome_meta().await.unwrap();
        // Mainnet may have empty outcomes — just verify the call succeeds
        let _ = meta.outcomes.len();
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn test_http_outcome_meta_testnet() {
        let client = hypercore::testnet();
        let meta = client.outcome_meta().await.unwrap();
        // Testnet should have outcome markets
        assert!(!meta.outcomes.is_empty());
        // Each outcome should have exactly 2 sides
        for o in &meta.outcomes {
            assert_eq!(
                o.side_specs.len(),
                2,
                "outcome {} should have 2 sides",
                o.outcome
            );
        }
    }

    #[cfg(feature = "http")]
    #[tokio::test]
    async fn test_http_outcome_markets_are_distinct() {
        for client in [hypercore::mainnet(), hypercore::testnet()] {
            let markets = client.outcomes().await.unwrap();
            assert!(!markets.is_empty());
            // Every side of every outcome is its own asset. Template outcomes name their sides
            // "template:Yes" and "template:No", which a match on "Yes" gave the same index.
            let unique: HashSet<usize> = markets.iter().map(|m| m.market).collect();
            assert_eq!(unique.len(), markets.len());
        }
    }

    #[test]
    fn outcome_meta_deserialize() {
        let json = r#"{
            "outcomes": [
                {
                    "outcome": 1273,
                    "name": "Recurring",
                    "description": "class:priceBinary|underlying:BTC|expiry:20260317-0300|targetPrice:74212|period:1d",
                    "sideSpecs": [{"name": "Yes"}, {"name": "No"}]
                },
                {
                    "outcome": 9,
                    "name": "Who will win the HL 100 meter dash?",
                    "description": "This race is yet to be scheduled.",
                    "sideSpecs": [{"name": "Hypurr"}, {"name": "Usain Bolt"}]
                }
            ],
            "questions": [
                {
                    "question": 1,
                    "name": "What will Hypurr eat?",
                    "description": "Food journal.",
                    "fallbackOutcome": 13,
                    "namedOutcomes": [10, 11, 12],
                    "settledNamedOutcomes": []
                }
            ]
        }"#;
        let meta: RawOutcomeMeta = serde_json::from_str(json).unwrap();
        assert_eq!(meta.outcomes.len(), 2);
        assert_eq!(meta.outcomes[0].outcome, 1273);
        assert_eq!(meta.outcomes[0].name, "Recurring");
        assert_eq!(meta.outcomes[0].side_specs.len(), 2);
        assert_eq!(meta.outcomes[0].side_specs[0].name, "Yes");
        assert_eq!(meta.outcomes[1].side_specs[1].name, "Usain Bolt");
        assert_eq!(meta.questions.len(), 1);
        assert_eq!(meta.questions[0].question, 1);
        assert_eq!(meta.questions[0].name, "What will Hypurr eat?");
        assert_eq!(meta.questions[0].description, "Food journal.");
        assert!(meta.questions[0].settled_named_outcomes.is_empty());
        assert_eq!(meta.questions[0].fallback_outcome, Some(13));
        assert_eq!(meta.questions[0].named_outcomes, vec![10, 11, 12]);
    }

    #[test]
    fn outcome_meta_empty() {
        let json = r#"{"outcomes": [], "questions": []}"#;
        let meta: RawOutcomeMeta = serde_json::from_str(json).unwrap();
        assert!(meta.outcomes.is_empty());
        assert!(meta.questions.is_empty());
    }

    #[test]
    fn outcome_info_deserialize_venue_fields() {
        // A deployer-listed outcome, and one of the daily "Recurring" markets, which have no
        // venue or deployer fee scale, as mainnet sends them.
        let json = r#"[
            {
                "outcome": 1472,
                "name": "template fallback",
                "description": "other",
                "sideSpecs": [{"name": "Yes"}, {"name": "No"}],
                "quoteToken": "USDC",
                "venue": "out",
                "deployerFeeScale": "1.0"
            },
            {
                "outcome": 3,
                "name": "Recurring",
                "description": "class:priceBinary|underlying:BTC|expiry:20260506-0600|targetPrice:80930|period:1d",
                "sideSpecs": [{"name": "Yes"}, {"name": "No"}],
                "quoteToken": "USDH"
            }
        ]"#;
        let outcomes: Vec<OutcomeInfo> = serde_json::from_str(json).unwrap();
        assert_eq!(outcomes[0].quote_token.as_deref(), Some("USDC"));
        assert_eq!(outcomes[0].venue.as_deref(), Some("out"));
        assert_eq!(outcomes[0].deployer_fee_scale, Some(Decimal::ONE));
        assert_eq!(outcomes[1].quote_token.as_deref(), Some("USDH"));
        assert_eq!(outcomes[1].venue, None);
        assert_eq!(outcomes[1].deployer_fee_scale, None);
    }

    #[test]
    fn outcome_markets_index_sides_by_position() {
        // Template outcomes do not name their first side "Yes". Matching on the name gave both
        // sides of these outcomes the second side's asset index.
        let json = r#"[
            {
                "outcome": 1472,
                "name": "template fallback",
                "description": "other",
                "sideSpecs": [{"name": "Yes"}, {"name": "No"}]
            },
            {
                "outcome": 8591,
                "name": "template:binaryPrice",
                "description": "perp:BTC|priceDescription:BTC-USDC perp mark|seconds:60|threshold:85734|time:20261005-0600",
                "sideSpecs": [{"name": "template:Yes"}, {"name": "template:No"}]
            },
            {
                "outcome": 6733,
                "name": "template:sportsContestWinner",
                "description": "shortNameA:Buccaneers|shortNameB:Cowboys",
                "sideSpecs": [{"name": "template:{shortNameA}"}, {"name": "template:{shortNameB}"}]
            }
        ]"#;
        let meta = OutcomeMeta {
            outcomes: serde_json::from_str(json).unwrap(),
            questions: vec![],
        };

        let markets: Vec<(String, usize, String)> = outcome_markets(&meta)
            .iter()
            .map(|m| (m.side.clone(), m.market, m.coin()))
            .collect();
        assert_eq!(
            markets,
            [
                ("Yes", 100_014_720, "#14720"),
                ("No", 100_014_721, "#14721"),
                ("template:Yes", 100_085_910, "#85910"),
                ("template:No", 100_085_911, "#85911"),
                ("template:{shortNameA}", 100_067_330, "#67330"),
                ("template:{shortNameB}", 100_067_331, "#67331"),
            ]
            .map(|(side, market, coin)| (side.to_string(), market, coin.to_string()))
        );
    }

    #[test]
    fn settled_outcome_deserialize() {
        // A standalone outcome, a named outcome of a settled question, and a named outcome of a
        // question that is still active, as mainnet and testnet send them.
        let standalone: SettledOutcome = serde_json::from_str(
            r#"{
                "spec": {
                    "outcome": 3,
                    "name": "Recurring",
                    "description": "class:priceBinary|underlying:BTC|expiry:20260506-0600|targetPrice:80930|period:1d",
                    "sideSpecs": [{"name": "Yes"}, {"name": "No"}],
                    "quoteToken": "USDH"
                },
                "settleFraction": "1.0",
                "details": "price:81290.9"
            }"#,
        )
        .unwrap();
        assert_eq!(standalone.spec.outcome, 3);
        assert_eq!(standalone.spec.quote_token.as_deref(), Some("USDH"));
        assert_eq!(standalone.settle_fraction, Decimal::ONE);
        assert_eq!(standalone.details, "price:81290.9");
        assert!(standalone.question.is_none());

        let named: SettledOutcome = serde_json::from_str(
            r#"{
                "spec": {
                    "outcome": 9,
                    "name": "Recurring Named Outcome",
                    "description": "index:2",
                    "sideSpecs": [{"name": "Yes"}, {"name": "No"}],
                    "quoteToken": "USDH"
                },
                "settleFraction": "0.0",
                "details": "price:79580.2",
                "question": {
                    "question": {"settled": 0},
                    "name": "Recurring",
                    "description": "class:priceBucket|underlying:BTC|expiry:20260508-0600|priceThresholds:79303,82540|period:1d"
                }
            }"#,
        )
        .unwrap();
        assert_eq!(named.settle_fraction, Decimal::ZERO);
        let question = named.question.unwrap();
        assert_eq!(question.question, OutcomeQuestionState::Settled(0));
        assert_eq!(question.name, "Recurring");

        let active: SettledOutcome = serde_json::from_str(
            r#"{
                "spec": {
                    "outcome": 12568,
                    "name": "template:sportsContestParticipant",
                    "description": "participant:Arsenal",
                    "sideSpecs": [{"name": "Yes"}, {"name": "No"}],
                    "quoteToken": "USDC",
                    "venue": "mig",
                    "deployerFeeScale": "1.0"
                },
                "settleFraction": "0.0",
                "details": "template",
                "question": {
                    "question": {"active": 979},
                    "name": "template:sportsContestResult",
                    "description": "participantA:Arsenal|participantB:Chelsea"
                }
            }"#,
        )
        .unwrap();
        assert_eq!(active.spec.venue.as_deref(), Some("mig"));
        assert_eq!(
            active.question.unwrap().question,
            OutcomeQuestionState::Active(979)
        );

        // The exchange answers null for an outcome that has not settled.
        let unsettled: Option<SettledOutcome> = serde_json::from_str("null").unwrap();
        assert!(unsettled.is_none());
    }

    #[test]
    fn outcome_question_state_keeps_unknown_shapes() {
        let state: OutcomeQuestionState = serde_json::from_str(r#"{"paused": 5}"#).unwrap();
        assert_eq!(
            state,
            OutcomeQuestionState::Other(serde_json::json!({"paused": 5}))
        );
    }
}
