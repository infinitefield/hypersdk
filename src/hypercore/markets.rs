//! Standalone fetchers for market and token metadata, and the wire types they parse.

use alloy::primitives::{B128, U256};
use anyhow::Context;
use reqwest::IntoUrl;
use rust_decimal::Decimal;
use serde::Deserialize;

use super::{
    Dex, InfoRequest, MarginMode, OutcomeMarket, OutcomeMeta, PerpMarket, PriceTick, SpotMarket,
    SpotToken, USDC_CONTRACT_IN_EVM, http::decode_json, outcome_markets,
};
use crate::Address;

/// Builds a POST of `request` to the `/info` path of `core_url`.
///
/// It stops short of sending so each caller keeps its own context on the send error, and a
/// bad URL keeps failing without one.
fn post_info(
    client: &reqwest::Client,
    core_url: impl IntoUrl,
    request: &InfoRequest,
) -> reqwest::Result<reqwest::RequestBuilder> {
    let mut url = core_url.into_url()?;
    url.set_path("/info");
    Ok(client.post(url).json(request))
}

async fn raw_spot_markets(
    core_url: impl IntoUrl,
    client: reqwest::Client,
) -> anyhow::Result<SpotTokens> {
    let resp = post_info(&client, core_url, &InfoRequest::SpotMeta)?
        .send()
        .await?;
    decode_json(resp, Some("spotMeta")).await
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
pub async fn spot_tokens(
    core_url: impl IntoUrl,
    client: reqwest::Client,
) -> anyhow::Result<Vec<SpotToken>> {
    let data = raw_spot_markets(core_url, client).await?;

    let spot_tokens: Vec<_> = data.tokens.into_iter().map(SpotToken::from).collect();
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
pub async fn spot_markets(
    core_url: impl IntoUrl,
    client: reqwest::Client,
) -> anyhow::Result<Vec<SpotMarket>> {
    let data = raw_spot_markets(core_url, client).await?;
    let mut markets = Vec::with_capacity(data.universe.len());

    let spot_tokens: Vec<_> = data.tokens.into_iter().map(SpotToken::from).collect();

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
/// - `core_url`: The HyperCore API URL (use [`mainnet_url()`](super::mainnet_url) or [`testnet_url()`](super::testnet_url))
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
pub async fn perp_dexes(
    core_url: impl IntoUrl,
    client: reqwest::Client,
) -> anyhow::Result<Vec<Dex>> {
    let resp = post_info(&client, core_url, &InfoRequest::PerpDexs)?
        .send()
        .await
        .context("info")?;

    let dexes: Vec<Option<PerpDex>> = decode_json(resp, Some("perpDexs")).await?;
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
pub async fn perp_dexs(
    core_url: impl IntoUrl,
    client: reqwest::Client,
) -> anyhow::Result<Vec<Dex>> {
    perp_dexes(core_url, client).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PerpDex {
    name: String,
}

/// Fetches all available perpetual futures markets from HyperCore.
///
/// Returns a list of all perpetual contracts with leverage, collateral, and margin information.
pub async fn perp_markets(
    core_url: impl IntoUrl,
    client: reqwest::Client,
    dex: Option<Dex>,
) -> anyhow::Result<Vec<PerpMarket>> {
    let url = core_url.into_url()?;

    // get it to gather the collateral token
    let spot = raw_spot_markets(url.clone(), client.clone()).await?;
    let request = InfoRequest::Meta {
        dex: dex.as_ref().map(|dex| dex.name.clone()),
    };
    let resp = post_info(&client, url, &request)?
        .send()
        .await
        .context("meta")?;
    let data: PerpTokens = decode_json(resp, Some("meta")).await?;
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
fn collateral_token(tokens: &[Token], index: usize) -> anyhow::Result<SpotToken> {
    let token = tokens
        .iter()
        .find(|token| token.index == index)
        .context("collateral token index not found")?;
    Ok(SpotToken::from(token.clone()))
}

/// Fetches outcome market metadata from HyperCore.
pub async fn outcome_meta(
    core_url: impl IntoUrl,
    client: reqwest::Client,
) -> anyhow::Result<OutcomeMeta> {
    let resp = post_info(&client, core_url, &InfoRequest::OutcomeMeta)?
        .send()
        .await
        .context("info")?;

    decode_json(resp, Some("outcomeMeta")).await
}

/// Fetch all outcome markets, returning one [`OutcomeMarket`] per side.
///
/// The market index is `100_000_000 + outcome * 10 + side_index`, where `side_index` is the
/// side's position in [`OutcomeInfo::side_specs`](super::OutcomeInfo::side_specs).
pub async fn outcomes(
    core_url: impl IntoUrl,
    client: reqwest::Client,
) -> anyhow::Result<Vec<OutcomeMarket>> {
    let meta = outcome_meta(core_url, client).await?;
    Ok(outcome_markets(&meta))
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
struct PerpTokens {
    universe: Vec<PerpUniverseItem>,
    collateral_token: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpotTokens {
    universe: Vec<SpotUniverseItem>,
    tokens: Vec<Token>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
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
    use std::sync::Arc;

    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
    };
    use url::Url;

    use super::*;
    use crate::hypercore::HttpError;

    async fn read_body(socket: &mut TcpStream) -> String {
        let mut request = Vec::new();
        let mut chunk = [0u8; 4096];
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
                return body[..length].to_owned();
            }
        }
    }

    async fn serve<F>(handler: F) -> Url
    where
        F: Fn(&str) -> (&'static str, &'static str, &'static str) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let handler = handler.clone();
                tokio::spawn(async move {
                    let body = read_body(&mut socket).await;
                    let (status, content_type, reply_body) = handler(&body);
                    let reply = format!(
                        "HTTP/1.1 {status}\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply_body}",
                        reply_body.len()
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                    let _ = socket.shutdown().await;
                    let mut drain = Vec::new();
                    let _ = socket.read_to_end(&mut drain).await;
                });
            }
        });
        format!("http://{addr}").parse().unwrap()
    }

    #[tokio::test]
    async fn metadata_reads_report_a_rate_limit_as_its_status() {
        let limited = [
            ("429 Too Many Requests", "application/json", "null"),
            (
                "429 Too Many Requests",
                "text/html",
                "<html><body>429 Too Many Requests</body></html>",
            ),
        ];
        for (status, content_type, body) in limited {
            let url = serve(move |_| (status, content_type, body)).await;
            let client = reqwest::Client::new();

            let errors = [
                (
                    "spotMeta",
                    spot_tokens(url.clone(), client.clone()).await.unwrap_err(),
                ),
                (
                    "spotMeta",
                    spot_markets(url.clone(), client.clone()).await.unwrap_err(),
                ),
                (
                    "perpDexs",
                    perp_dexes(url.clone(), client.clone()).await.unwrap_err(),
                ),
                (
                    "spotMeta",
                    perp_markets(url.clone(), client.clone(), None)
                        .await
                        .unwrap_err(),
                ),
                (
                    "outcomeMeta",
                    outcome_meta(url.clone(), client.clone()).await.unwrap_err(),
                ),
                (
                    "outcomeMeta",
                    outcomes(url.clone(), client.clone()).await.unwrap_err(),
                ),
            ];
            for (label, err) in errors {
                let text = format!("{err:#}");
                assert!(
                    text.contains(&format!("[{label}] HTTP 429")) && text.contains(body),
                    "{label}: {text}"
                );
                let http = err
                    .downcast_ref::<HttpError>()
                    .unwrap_or_else(|| panic!("{label}: {text}"));
                assert!(http.is_rate_limited(), "{label}: {text}");
                assert_eq!(http.label.as_deref(), Some(label));
            }
        }
    }

    #[tokio::test]
    async fn perp_markets_reports_a_rate_limit_on_meta_as_its_status() {
        let limited = [
            ("429 Too Many Requests", "application/json", "null"),
            (
                "429 Too Many Requests",
                "text/html",
                "<html><body>429 Too Many Requests</body></html>",
            ),
        ];
        for (status, content_type, body) in limited {
            let url = serve(move |req| {
                if req.contains("\"spotMeta\"") {
                    (
                        "200 OK",
                        "application/json",
                        r#"{"universe":[],"tokens":[]}"#,
                    )
                } else {
                    (status, content_type, body)
                }
            })
            .await;

            let err = perp_markets(url, reqwest::Client::new(), None)
                .await
                .unwrap_err();
            let text = format!("{err:#}");
            assert!(
                text.contains("[meta] HTTP 429") && text.contains(body),
                "{text}"
            );
            let http = err
                .downcast_ref::<HttpError>()
                .unwrap_or_else(|| panic!("{text}"));
            assert!(http.is_rate_limited(), "{text}");
            assert_eq!(http.label.as_deref(), Some("meta"));
        }
    }

    #[tokio::test]
    async fn metadata_reads_name_the_request_when_the_body_does_not_decode() {
        let url = serve(|_| ("200 OK", "application/json", "null")).await;
        let err = perp_dexes(url, reqwest::Client::new()).await.unwrap_err();
        assert!(
            format!("{err:#}").contains("[perpDexs] body=null"),
            "{err:#}"
        );
    }
}
