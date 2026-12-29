//! Morpho Blue lending protocol integration.
//!
//! This module provides clients for interacting with Morpho Blue, a decentralized
//! lending protocol, and MetaMorpho vaults on HyperEVM.
//!
//! # Overview
//!
//! Morpho Blue is an efficient lending protocol that allows users to:
//! - Supply assets to earn interest
//! - Borrow assets with collateral
//! - Create isolated lending markets
//!
//! MetaMorpho vaults aggregate multiple Morpho markets to optimize yields.
//!
//! # Clients
//!
//! - [`Client`]: For interacting with individual Morpho Blue markets
//! - [`MetaClient`]: For interacting with MetaMorpho vaults
//!
//! # Examples
//!
//! ## Query Market APY
//!
//! ```no_run
//! use hypersdk::hyperevm::morpho;
//! use hypersdk::Address;
//!
//! # async fn example() -> anyhow::Result<()> {
//! let client = morpho::Client::mainnet().await?;
//!
//! let morpho_addr: Address = "0x...".parse()?;
//! let market_id = [0u8; 32].into();
//!
//! let apy = client.apy::<f64, _>(morpho_addr, market_id, |e| e.exp()).await?;
//! println!("Borrow APY: {:.2}%", apy.borrow * 100.0);
//! println!("Supply APY: {:.2}%", apy.supply * 100.0);
//! # Ok(())
//! # }
//! ```
//!
//! ## Query MetaMorpho Vault APY
//!
//! ```no_run
//! use hypersdk::hyperevm::morpho;
//! use hypersdk::{U256, Address};
//!
//! # async fn example() -> anyhow::Result<()> {
//! let client = morpho::MetaClient::mainnet().await?;
//!
//! let vault_addr: Address = "0x...".parse()?;
//! let vault_apy = client.apy::<f64, _>(vault_addr, |e| e.exp()).await?;
//!
//! println!("Vault APY: {:.2}%", vault_apy.apy::<f64, _>(|v| v.to::<u128>() as f64 / 1e18) * 100.0);
//! println!("Fee: {:.2}%", vault_apy.fee * U256::from(100));
//! # Ok(())
//! # }
//! ```

use std::ops::{Add, Div, Mul, Sub};

use alloy::{
    primitives::{Address, FixedBytes, U256},
    providers::Provider,
    transports::TransportError,
};
use rust_decimal::prelude::{FromPrimitive, One, ToPrimitive};

use crate::hyperevm::{
    DEFAULT_RPC_URL, DynProvider,
    morpho::contracts::{
        IIrm,
        IMetaMorpho::{self, IMetaMorphoInstance},
        IMorpho::{self, IMorphoInstance},
        Market, MarketParams,
    },
};

pub mod contracts;

/// 1e18, the fixed-point scale Morpho uses for rates and fees.
const WAD: u128 = 1_000_000_000_000_000_000;

/// Converts `value` into the caller's numeric type.
fn from_u128<T: FromPrimitive>(value: u128) -> anyhow::Result<T> {
    T::from_u128(value).ok_or_else(|| anyhow::anyhow!("unable to convert u128 into Float"))
}

/// Morpho market identifier.
///
/// A 32-byte unique identifier for a Morpho Blue market.
pub type MarketId = FixedBytes<32>;

/// Annual Percentage Yield (APY) for a Morpho market.
///
/// Contains both borrow and supply APY rates for a lending market.
///
/// # Example
///
/// Query APY for a market: `client.apy(morpho_addr, market_id).await?`
/// Access borrow and supply APY via `apy.borrow` and `apy.supply` fields.
#[derive(Debug, Clone)]
pub struct PoolApy<T128> {
    /// Market parameters (loan token, collateral, oracle, IRM, LLTV)
    pub params: MarketParams,
    /// Current market state (supply, borrow, fees)
    pub market: Market,
    /// Borrow APY as a decimal (0.05 = 5%)
    pub borrow: T128,
    /// Supply APY as a decimal (0.03 = 3%)
    pub supply: T128,
}

/// MetaMorpho vault APY information.
///
/// A MetaMorpho vault aggregates multiple Morpho markets to optimize yields.
/// This struct contains all the information needed to calculate the vault's APY.
///
/// # Example
///
/// Query vault APY: `client.apy(vault_addr).await?`
/// Calculate effective APY after fees using `vault_apy.apy()` method.
/// Individual market data available in `vault_apy.components`.
#[derive(Debug, Clone)]
pub struct VaultApy<T128> {
    /// Individual markets that compose this vault
    pub components: Vec<VaultSupply<T128>>,
    /// Vault management fee (raw U256 value, divide by 1e18)
    pub fee: U256,
    /// Total assets deposited into the vault (raw U256 value)
    pub total_deposits: U256,
}

#[derive(Debug, Clone)]
pub struct VaultSupply<T128> {
    pub supplied_shares: U256,
    pub pool: PoolApy<T128>,
    /// Supply APY as U256 (scaled by 1e18, e.g., 0.05 * 1e18 = 5% APY)
    pub supply_apy: T128,
}

impl<T128> VaultApy<T128>
where
    T128: ToPrimitive,
{
    /// Calculates the effective vault APY after fees.
    ///
    /// This is a weighted average of all underlying market APYs, adjusted for
    /// the vault's management fee. Components whose `supply_apy` does not fit in
    /// `u128` are skipped instead of aborting the process.
    ///
    /// The return value is scaled to 18 decimals. Which means, if the
    /// APY of a vault is 4.20% the string representation of your decimal
    /// implementation should be close to `0.042`.
    ///
    /// # Type Parameters
    ///
    /// - `T`: The numeric type to use for calculations (e.g., f64, Decimal, etc.)
    ///   Must support arithmetic operations and conversion from U256.
    /// - `F`: Conversion function from U256 to T
    ///
    /// # Arguments
    ///
    /// - `convert`: Function to convert U256 values to your numeric type
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hyperevm::morpho;
    /// use hypersdk::Address;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = morpho::MetaClient::mainnet().await?;
    /// let vault_addr: Address = "0x...".parse()?;
    /// let vault_apy = client.apy::<f64, _>(vault_addr, |value| value.exp()).await?;
    ///
    /// // Using f64
    /// let apy_f64 = vault_apy.apy(|u| u.to::<u128>() as f64);
    ///
    /// // Using a custom Decimal type (rust_decimal example)
    /// // let apy_decimal = vault_apy.apy(|u| Decimal::from_u128(u.to::<u128>()).unwrap());
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn apy<T256, F>(&self, convert: F) -> T256
    where
        T256: Add<T256, Output = T256>
            + Sub<T256, Output = T256>
            + Mul<T256, Output = T256>
            + Div<T256, Output = T256>
            + One
            + Copy,
        F: Fn(U256) -> T256,
    {
        let zero = convert(U256::ZERO);
        let wad = convert(U256::from(WAD));

        if self.total_deposits.is_zero() {
            return zero;
        }

        let total_deposits = convert(self.total_deposits);
        let fee = convert(self.fee);

        let fee_multiplier = (wad - fee) / wad;

        let gross_apy = self
            .components
            .iter()
            .filter_map(|component| {
                if component.pool.market.totalSupplyShares == 0 {
                    return None;
                }

                // Convert shares to assets: shares * total_assets / total_shares = assets.
                // Done in U256 because the product overflows types like `Decimal`.
                let supplied_assets = convert(
                    component.supplied_shares * U256::from(component.pool.market.totalSupplyAssets)
                        / U256::from(component.pool.market.totalSupplyShares),
                );
                let supply_apy_raw = component.supply_apy.to_u128()?;
                let supply_apy = convert(U256::from(supply_apy_raw));
                // Divide first, `supplied_assets * supply_apy` can overflow too.
                Some(supplied_assets / total_deposits * supply_apy)
            })
            .fold(zero, |acc, x| acc + x);

        gross_apy * fee_multiplier / wad
    }

    /// Returns the number of markets in the vault.
    #[must_use]
    pub fn market_count(&self) -> usize {
        self.components.len()
    }
}

/// Client for Morpho Blue lending markets.
///
/// Provides methods for querying market information and calculating APYs.
///
/// # Example
///
/// ```no_run
/// use hypersdk::hyperevm::morpho;
/// use hypersdk::Address;
///
/// # async fn example() -> anyhow::Result<()> {
/// // Create a mainnet client
/// let client = morpho::Client::mainnet().await?;
///
/// // Query a market's APY
/// let morpho_addr: Address = "0x...".parse()?;
/// let market_id = [0u8; 32].into();
/// let apy = client.apy::<f64, _>(morpho_addr, market_id, |e| e.exp()).await?;
///
/// println!("Supply APY: {:.2}%", apy.supply * 100.0);
/// # Ok(())
/// # }
/// ```
pub struct Client<P>
where
    P: Provider,
{
    provider: P,
}

impl Client<DynProvider> {
    /// Creates a client for HyperEVM mainnet.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hyperevm::morpho;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = morpho::Client::mainnet().await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn mainnet() -> Result<Self, TransportError> {
        Self::mainnet_with_url(DEFAULT_RPC_URL).await
    }

    /// Creates a client with a custom RPC URL.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hyperevm::morpho;
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let client = morpho::Client::mainnet_with_url("https://custom-rpc.example.com").await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn mainnet_with_url(url: &str) -> Result<Self, TransportError> {
        let provider = DynProvider::new(super::mainnet_with_url(url).await?);
        Ok(Self::new(provider))
    }
}

impl<P> Client<P>
where
    P: Provider + Clone,
{
    /// Creates a new Morpho client with a custom provider.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hyperevm::{self, morpho};
    ///
    /// # async fn example() -> anyhow::Result<()> {
    /// let provider = hyperevm::mainnet().await?;
    /// let client = morpho::Client::new(provider);
    /// # Ok(())
    /// # }
    /// ```
    pub fn new(provider: P) -> Self {
        Self { provider }
    }

    /// Returns a reference to the underlying provider.
    pub fn provider(&self) -> &P {
        &self.provider
    }

    /// Creates a Morpho contract instance at the given address.
    ///
    /// Use this to call Morpho contract methods directly.
    pub fn instance(&self, address: Address) -> IMorphoInstance<P> {
        IMorpho::new(address, self.provider.clone())
    }

    /// Calculates the APY for a specific Morpho market.
    ///
    /// This helper types require a type that can handle big decimal conversions
    /// for precision. Using a simple f64 might overflow, cause conversion errors
    /// or be unprecise enough.
    ///
    /// You can still use f64.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use hypersdk::hyperevm::{DynProvider, morpho::{self, MetaClient}};
    /// use hypersdk::Address;
    ///
    /// async fn example(provider: DynProvider, contract: Address) -> anyhow::Result<()> {
    ///     let vault = MetaClient::new(provider)
    ///         .apy::<f64, _>(contract, |e| e.exp())
    ///         .await?;
    ///
    ///     println!(
    ///         "apy: {}%",
    ///         vault.apy(|v| v.to::<i128>() as f64 / 1e18) * 100.0
    ///     );
    ///
    ///     Ok(())
    /// }
    /// ```
    pub async fn apy<T128, F>(
        &self,
        address: Address,
        market_id: MarketId,
        exp: F,
    ) -> anyhow::Result<PoolApy<T128>>
    where
        T128: FromPrimitive
            + Add<T128, Output = T128>
            + Sub<T128, Output = T128>
            + Mul<T128, Output = T128>
            + Div<T128, Output = T128>
            + One
            + Copy,
        F: FnOnce(T128) -> T128,
    {
        let morpho = IMorpho::new(address, self.provider.clone());
        let (params, market) = self
            .provider
            .multicall()
            .add(morpho.idToMarketParams(market_id))
            .add(morpho.market(market_id))
            .aggregate()
            .await?;
        self.apy_with(params, market, exp).await
    }

    /// Returns the APY of the market.
    pub async fn apy_with<T128, F>(
        &self,
        params: impl Into<MarketParams>,
        market: impl Into<Market>,
        exp: F,
    ) -> anyhow::Result<PoolApy<T128>>
    where
        T128: FromPrimitive
            + Sub<T128, Output = T128>
            + Mul<T128, Output = T128>
            + Div<T128, Output = T128>
            + One
            + Copy,
        F: FnOnce(T128) -> T128,
    {
        let params = params.into();
        let market = market.into();
        anyhow::ensure!(
            market.totalSupplyAssets > 0,
            "market has no assets supplied"
        );

        let irm = IIrm::new(params.irm, self.provider.clone());
        let rate = irm
            .borrowRateView(params.into(), market.into())
            .call()
            .await?;

        let wad: T128 = from_u128(WAD)?;
        let seconds_in_a_year: T128 = from_u128(31_536_000)?;
        let one = T128::one();

        let fee = from_u128::<T128>(market.fee)? / wad;
        let utilization = from_u128::<T128>(market.totalBorrowAssets)?
            / from_u128::<T128>(market.totalSupplyAssets)?;
        let rate = from_u128::<T128>(rate.to::<u128>())? / wad;
        let borrow_apy = (exp)(rate * seconds_in_a_year) - one;
        let supply_apy = borrow_apy * utilization * (one - fee);

        Ok(PoolApy {
            params,
            market,
            borrow: borrow_apy,
            supply: supply_apy,
        })
    }
}

/// MetaMorpho client
pub struct MetaClient<P>
where
    P: Provider,
{
    provider: P,
}

impl MetaClient<DynProvider> {
    /// Creates a client for mainnet.
    pub async fn mainnet() -> Result<Self, TransportError> {
        Self::mainnet_with_url(DEFAULT_RPC_URL).await
    }

    /// Creates a client for mainnet.
    pub async fn mainnet_with_url(url: &str) -> Result<Self, TransportError> {
        let provider = DynProvider::new(super::mainnet_with_url(url).await?);
        Ok(Self::new(provider))
    }
}

impl<P> MetaClient<P>
where
    P: Provider + Clone,
{
    /// Create a uniswap client.
    pub fn new(provider: P) -> Self {
        Self { provider }
    }

    /// Returns the root provider.
    pub fn provider(&self) -> &P {
        &self.provider
    }

    /// Creates a MetaMorphoInstance.
    pub fn instance(&self, address: Address) -> IMetaMorphoInstance<P> {
        IMetaMorpho::new(address, self.provider.clone())
    }

    /// Returns the pool's APY.
    ///
    /// <https://github.com/morpho-org/metamorpho-v1.1/blob/main/src/MetaMorphoV1_1.sol#L796>
    pub async fn apy<T128, F>(&self, address: Address, exp: F) -> anyhow::Result<VaultApy<T128>>
    where
        T128: FromPrimitive
            + Add<T128, Output = T128>
            + Sub<T128, Output = T128>
            + Mul<T128, Output = T128>
            + Div<T128, Output = T128>
            + One
            + Copy,
        F: FnOnce(T128) -> T128 + Copy,
    {
        let wad: T128 = from_u128(WAD)?;

        let meta_morpho = IMetaMorpho::new(address, self.provider.clone());
        let (fee, withdraw_queue_len, total_assets, morpho_addr) = self
            .provider
            .multicall()
            .add(meta_morpho.fee())
            .add(meta_morpho.withdrawQueueLength())
            .add(meta_morpho.totalAssets())
            .add(meta_morpho.MORPHO())
            .aggregate()
            .await?;
        let withdraw_queue_len = withdraw_queue_len.to::<usize>();

        let morpho = IMorpho::new(morpho_addr, self.provider.clone());

        let mut apy = VaultApy {
            components: vec![],
            fee: U256::from(fee),
            total_deposits: total_assets,
        };
        // The withdraw queue holds every market the vault can have assets in. The supply queue
        // only lists where new deposits go.
        for i in 0..withdraw_queue_len {
            // TODO: is there a way to aggregate this?
            let market_id = meta_morpho.withdrawQueue(U256::from(i)).call().await?;

            let (config, params, market) = self
                .provider
                .multicall()
                .add(meta_morpho.config(market_id))
                .add(morpho.idToMarketParams(market_id))
                .add(morpho.market(market_id))
                .aggregate()
                .await?;

            // An empty market adds nothing to the APY and `apy_with` rejects it.
            if !config.enabled
                || market.totalSupplyAssets == 0
                || params.irm.is_zero()
                || params.collateralToken.is_zero()
                || params.loanToken.is_zero()
            {
                // println!("{} has no IRM?", market_id);
                continue;
            }

            let position = morpho
                .position(market_id, *meta_morpho.address())
                .call()
                .await?;

            let pool = Client::new(self.provider.clone())
                .apy_with::<T128, F>(params, market, exp)
                .await?;

            let supply_apy = pool.supply * wad;

            apy.components.push(VaultSupply {
                supplied_shares: position.supplyShares,
                pool,
                supply_apy,
            });
        }

        Ok(apy)
    }
}

#[cfg(test)]
mod tests {
    use alloy::primitives::address;
    use rust_decimal::{Decimal, dec};

    use super::*;

    #[test]
    fn vault_apy_does_not_overflow_decimal() {
        // Gauntlet USDC position in market 0xe7aa0468. shares * assets is 2.4e30 and
        // `Decimal::MAX` is 7.9e28.
        let supplied_shares = U256::from(400_675_195_336_398_826u128);
        let market = Market {
            totalSupplyAssets: 5_919_394_897_548,
            totalSupplyShares: 5_919_394_897_548_000_000,
            totalBorrowAssets: 0,
            totalBorrowShares: 0,
            lastUpdate: 0,
            fee: 0,
        };
        let apy = VaultApy {
            components: vec![VaultSupply {
                supplied_shares,
                pool: PoolApy {
                    params: MarketParams {
                        loanToken: Address::ZERO,
                        collateralToken: Address::ZERO,
                        oracle: Address::ZERO,
                        irm: Address::ZERO,
                        lltv: U256::ZERO,
                    },
                    market,
                    borrow: dec!(0.1),
                    supply: dec!(0.1),
                },
                supply_apy: dec!(0.1) * Decimal::from(WAD),
            }],
            fee: U256::from(WAD / 10),
            // Twice what the position is worth.
            total_deposits: U256::from(801_350_390_672u128),
        };

        let net = apy.apy(|v| Decimal::from(v.to::<u128>()));
        // 10% on half of the assets minus the 10% fee.
        assert!((net - dec!(0.045)).abs() < dec!(0.000001), "net {net}");
    }

    #[tokio::test]
    #[ignore = "hits HyperEVM mainnet; run manually"]
    async fn vault_apy_covers_all_vault_assets() {
        // Gauntlet USDC keeps most of its assets in markets outside its supply queue.
        let vault = address!("0x08C00F8279dFF5B0CB5a04d349E7d79708Ceadf3");
        let client = MetaClient::mainnet().await.unwrap();
        let apy = client.apy::<f64, _>(vault, |e| e.exp()).await.unwrap();

        let supplied: U256 = apy
            .components
            .iter()
            .filter(|c| c.pool.market.totalSupplyShares > 0)
            .map(|c| {
                c.supplied_shares * U256::from(c.pool.market.totalSupplyAssets)
                    / U256::from(c.pool.market.totalSupplyShares)
            })
            .sum();
        let covered = supplied.to::<u128>() as f64 / apy.total_deposits.to::<u128>() as f64;
        println!(
            "{} markets cover {covered:.4} of the assets, net apy {:.4}",
            apy.market_count(),
            apy.apy(|v| v.to::<u128>() as f64)
        );
        // `totalAssets` includes interest the markets have not accrued yet.
        assert!((0.98..1.02).contains(&covered), "covered {covered}");
    }
}
