//! Presigning helpers, UTC nonce/time parsing, curl formatting, and submission.

use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use alloy::primitives::Address;
use anyhow::{Context, ensure};
use chrono::{DateTime, NaiveDateTime, Utc};
use clap::Args;
use hypersdk::hypercore::{
    self, Chain, HttpClient, NonceHandler,
    api::{Action, ActionRequest, OkResponse, Response},
};

/// Shared `--presign` and `--curl` options for signed commands.
#[derive(Args, Clone, Debug, Default)]
pub struct PresignArgs {
    /// Sign for a given nonce (unix ms) or UTC time (e.g. "2026-12-01 20:30:30")
    /// without submitting, and print the signed ActionRequest JSON to stdout.
    #[arg(long, value_name = "NONCE_OR_UTC_TIME", value_parser = parse_presign_nonce)]
    pub presign: Option<u64>,

    /// Print a ready-to-run curl command instead of raw JSON (requires --presign).
    #[arg(long, requires = "presign")]
    pub curl: bool,
}

impl PresignArgs {
    /// Returns `true` when presign mode is active.
    pub fn is_enabled(&self) -> bool {
        self.presign.is_some()
    }

    /// Returns the presign nonce if set, otherwise generates a fresh current nonce.
    pub fn nonce_or_now(&self) -> u64 {
        self.presign
            .unwrap_or_else(|| NonceHandler::default().next())
    }

    /// Emit the presigned `ActionRequest` to stdout as JSON or as a `curl` command.
    pub fn emit(&self, request: &ActionRequest, chain: Chain) -> anyhow::Result<()> {
        eprintln!(
            "Presigned for nonce {} ({}) on {chain}",
            request.nonce,
            format_nonce_utc(request.nonce)
        );
        if self.curl {
            println!("{}", format_curl(request, chain)?);
        } else {
            println!("{}", serde_json::to_string_pretty(request)?);
        }
        Ok(())
    }
}

/// Submit a presigned `ActionRequest` JSON payload to the Hyperliquid exchange.
#[derive(Args)]
pub struct SubmitCmd {
    /// Path to a JSON file with a presigned ActionRequest, or "-" (or omit) to read stdin.
    pub input: Option<PathBuf>,

    /// Target chain for submission.
    #[arg(long, default_value = "mainnet")]
    pub chain: Chain,

    /// Print a ready-to-run curl command instead of submitting.
    #[arg(long)]
    pub curl: bool,
}

impl SubmitCmd {
    pub async fn run(self) -> anyhow::Result<()> {
        let raw = read_input(self.input.as_deref())?;
        let request: ActionRequest =
            serde_json::from_str(&raw).context("failed to parse presigned ActionRequest JSON")?;
        let signer = validate_action_request(&request, self.chain)?;

        if self.curl {
            println!("{}", format_curl(&request, self.chain)?);
            return Ok(());
        }

        eprintln!(
            "Submitting presigned action from {signer} with nonce {} ({}) to {}...",
            request.nonce,
            format_nonce_utc(request.nonce),
            self.chain
        );

        let client = HttpClient::new(self.chain);
        match client.send(request).await? {
            Response::Ok(OkResponse::Default) => println!("Success!"),
            Response::Ok(other) => println!("{}", serde_json::to_string_pretty(&other)?),
            Response::Err(err) => anyhow::bail!("{err}"),
        }
        Ok(())
    }
}

fn read_input(path: Option<&Path>) -> anyhow::Result<String> {
    match path {
        Some(path) if path != Path::new("-") => {
            fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))
        }
        _ => {
            let mut buf = String::new();
            io::stdin()
                .read_to_string(&mut buf)
                .context("failed to read presigned payload from stdin")?;
            Ok(buf)
        }
    }
}

/// Parse a nonce in unix milliseconds or a UTC timestamp string into milliseconds since epoch.
///
/// Naive timestamps (without an explicit offset) are always interpreted as UTC.
pub fn parse_presign_nonce(input: &str) -> Result<u64, String> {
    let s = input.trim();
    if s.is_empty() {
        return Err("presign value cannot be empty".into());
    }

    if s.bytes().all(|b| b.is_ascii_digit()) {
        return s
            .parse::<u64>()
            .map_err(|err| format!("invalid unix millisecond nonce '{s}': {err}"));
    }

    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return datetime_to_nonce(dt.with_timezone(&Utc));
    }

    let utc_str = strip_utc_suffix(s);
    const FORMATS: &[&str] = &[
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M",
    ];
    for fmt in FORMATS {
        if let Ok(naive) = NaiveDateTime::parse_from_str(utc_str, fmt) {
            return datetime_to_nonce(naive.and_utc());
        }
    }

    Err(format!(
        "invalid presign nonce or UTC time '{s}': expected unix ms (e.g. 1796157030000) or UTC time (e.g. \"2026-12-01 20:30:30\" or \"2026-12-01T20:30:30Z\")"
    ))
}

fn strip_utc_suffix(s: &str) -> &str {
    let bytes = s.as_bytes();
    if bytes.len() >= 3 && s[bytes.len() - 3..].eq_ignore_ascii_case("UTC") {
        s[..bytes.len() - 3].trim_end()
    } else if !bytes.is_empty() && bytes[bytes.len() - 1].eq_ignore_ascii_case(&b'Z') {
        s[..bytes.len() - 1].trim_end()
    } else {
        s
    }
}

fn datetime_to_nonce(dt: DateTime<Utc>) -> Result<u64, String> {
    u64::try_from(dt.timestamp_millis())
        .map_err(|_| "timestamp must be on or after 1970-01-01 00:00:00 UTC".into())
}

/// Render a millisecond nonce as a UTC timestamp string.
pub fn format_nonce_utc(nonce: u64) -> String {
    i64::try_from(nonce)
        .ok()
        .and_then(DateTime::<Utc>::from_timestamp_millis)
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S%.3f UTC").to_string())
        .unwrap_or_else(|| "invalid timestamp".to_string())
}

/// Format an `ActionRequest` as a ready-to-run `curl` command targeting `/exchange`.
pub fn format_curl(request: &ActionRequest, chain: Chain) -> anyhow::Result<String> {
    let mut url = match chain {
        Chain::Mainnet => hypercore::mainnet_url(),
        Chain::Testnet => hypercore::testnet_url(),
    };
    url.set_path("/exchange");

    let body = serde_json::to_string(request)?;
    let escaped = body.replace('\'', "'\\''");
    Ok(format!(
        "curl -X POST {url} \\\n  -H 'Content-Type: application/json' \\\n  -d '{escaped}'"
    ))
}

/// Verify that a parsed `ActionRequest` matches `chain` and has valid recoverable signature(s).
pub fn validate_action_request(request: &ActionRequest, chain: Chain) -> anyhow::Result<Address> {
    let expires_after = request
        .expires_after
        .map(|ts| {
            i64::try_from(ts)
                .ok()
                .and_then(DateTime::<Utc>::from_timestamp_millis)
                .ok_or_else(|| anyhow::anyhow!("invalid expiresAfter timestamp {ts}"))
        })
        .transpose()?;

    if let Action::MultiSig(multi) = &request.action {
        ensure!(
            multi
                .signature_chain_id
                .eq_ignore_ascii_case(chain.arbitrum_id()),
            "multisig request signatureChainId {} does not match --chain {chain} ({})",
            multi.signature_chain_id,
            chain.arbitrum_id()
        );
        if let Some(embedded) = embedded_chain(&multi.payload.action) {
            ensure!(
                embedded == chain,
                "multisig inner action targets {embedded}, but --chain is {chain}"
            );
        }
        ensure!(
            !multi.signatures.is_empty(),
            "multisig request has no inner signatures"
        );
        let outer_signer: Address = multi
            .payload
            .outer_signer
            .parse()
            .context("invalid outerSigner address in multisig payload")?;
        let recovered = request
            .recover(chain)
            .context("failed to recover multisig lead signature")?;
        ensure!(
            recovered == outer_signer,
            "multisig lead signature recovered {recovered}, expected outerSigner {outer_signer} (check --chain)"
        );
        for (i, sig) in multi.signatures.iter().enumerate() {
            multi
                .payload
                .recover_with_context(
                    sig,
                    request.nonce,
                    request.vault_address,
                    expires_after,
                    chain,
                )
                .with_context(|| format!("failed to recover multisig inner signature #{i}"))?;
        }
        return Ok(recovered);
    }

    if let Some(embedded) = embedded_chain(&request.action) {
        ensure!(
            embedded == chain,
            "action targets {embedded}, but --chain is {chain}"
        );
    }
    request
        .recover(chain)
        .context("failed to verify action signature")
}

fn embedded_chain(action: &Action) -> Option<Chain> {
    match action {
        Action::UsdSend(a) => Some(a.hyperliquid_chain),
        Action::SendAsset(a) => Some(a.hyperliquid_chain),
        Action::SendToEvmWithData(a) => Some(a.hyperliquid_chain),
        Action::SpotSend(a) => Some(a.hyperliquid_chain),
        Action::ApproveAgent(a) => Some(a.hyperliquid_chain),
        Action::ApproveBuilderFee(a) => Some(a.hyperliquid_chain),
        Action::ConvertToMultiSigUser(a) => Some(a.hyperliquid_chain),
        Action::UserDexAbstraction(a) => Some(a.hyperliquid_chain),
        Action::UserSetAbstraction(a) => Some(a.hyperliquid_chain),
        Action::UserPortfolioMargin(a) => Some(a.hyperliquid_chain),
        Action::LinkStakingUser(a) => Some(a.hyperliquid_chain),
        Action::StakingLinkDisableTradingUser(a) => Some(a.hyperliquid_chain),
        Action::Withdraw3(a) => Some(a.hyperliquid_chain),
        Action::UsdClassTransfer(a) => Some(a.hyperliquid_chain),
        Action::CDeposit(a) => Some(a.hyperliquid_chain),
        Action::CWithdraw(a) => Some(a.hyperliquid_chain),
        Action::TokenDelegate(a) => Some(a.hyperliquid_chain),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use alloy::signers::local::PrivateKeySigner;
    use hypersdk::hypercore::{
        api::{
            Action, ApproveAgent, CValidatorAction, MultiSigAction, MultiSigPayload,
            ValidatorL1Vote, ValidatorProfileChange,
        },
        signing::{multisig_collect_signatures, multisig_lead_msg},
    };

    use super::*;

    #[test]
    fn parses_raw_nonces_and_utc_timestamps() {
        // 2026-12-01 20:30:30 UTC == 1_796_157_030_000 ms
        let expected = 1_796_157_030_000u64;
        for input in [
            "1796157030000",
            " 1796157030000 ",
            "2026-12-01 20:30:30",
            "2026-12-01 20:30:30 UTC",
            "2026-12-01 20:30:30 utc",
            "2026-12-01 20:30:30Z",
            "2026-12-01T20:30:30",
            "2026-12-01T20:30:30Z",
            "2026-12-01T20:30:30+00:00",
            "2026-12-01T21:30:30+01:00",
            "2026-12-01 20:30:30.000",
        ] {
            assert_eq!(parse_presign_nonce(input).unwrap(), expected, "{input}");
        }

        assert_eq!(
            parse_presign_nonce("2026-12-01 20:30:30.456").unwrap(),
            expected + 456
        );
        assert_eq!(
            parse_presign_nonce("2026-12-01 20:30").unwrap(),
            expected - 30_000
        );
        assert_eq!(format_nonce_utc(expected), "2026-12-01 20:30:30.000 UTC");
    }

    #[test]
    fn rejects_invalid_or_pre_epoch_presign_inputs() {
        for bad in [
            "",
            "   ",
            "-100",
            "not-a-date",
            "2026-13-01 00:00:00",
            "1969-12-31 23:59:59",
        ] {
            assert!(parse_presign_nonce(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn formats_curl_with_chain_url_and_shell_escaping() {
        let signer = PrivateKeySigner::random();
        let nonce = parse_presign_nonce("2026-12-01 20:30:30").unwrap();
        let action =
            Action::CValidatorAction(CValidatorAction::ChangeProfile(ValidatorProfileChange {
                node_ip: None,
                name: Some("Alice's Validator".into()),
                description: None,
                unjailed: true,
                disable_delegations: None,
                commission_bps: None,
                signer: None,
            }));
        let request = action
            .sign_sync(&signer, nonce, None, None, Chain::Testnet)
            .unwrap();

        let curl = format_curl(&request, Chain::Testnet).unwrap();
        assert!(curl.starts_with("curl -X POST https://api.hyperliquid-testnet.xyz/exchange \\"));
        assert!(curl.contains("-H 'Content-Type: application/json'"));
        assert!(curl.contains("Alice'\\''s Validator"));
        assert!(curl.contains(&format!("\"nonce\":{nonce}")));

        let mainnet_curl = format_curl(&request, Chain::Mainnet).unwrap();
        assert!(mainnet_curl.starts_with("curl -X POST https://api.hyperliquid.xyz/exchange \\"));
    }

    #[tokio::test]
    async fn validates_single_and_multisig_presigned_requests_and_catches_chain_mismatch() {
        let lead = PrivateKeySigner::random();
        let cosigner = PrivateKeySigner::random();
        let multisig_addr: Address = "0x1111111111111111111111111111111111111111"
            .parse()
            .unwrap();
        let nonce = parse_presign_nonce("2026-12-01 20:30:30").unwrap();

        // Single-signer validator L1 vote
        let single_action = Action::ValidatorL1Vote(ValidatorL1Vote {
            delist: "PNUT".into(),
        });
        let single_req = single_action
            .sign(&lead, nonce, None, None, Chain::Mainnet)
            .await
            .unwrap();
        let single_json = serde_json::to_string(&single_req).unwrap();
        let parsed: ActionRequest = serde_json::from_str(&single_json).unwrap();
        assert_eq!(
            validate_action_request(&parsed, Chain::Mainnet).unwrap(),
            lead.address()
        );

        // Single-signer user-signed action detects chain mismatch
        let approve = Action::ApproveAgent(ApproveAgent {
            signature_chain_id: Chain::Testnet.arbitrum_id().to_owned(),
            hyperliquid_chain: Chain::Testnet,
            agent_address: cosigner.address(),
            agent_name: Some("pub".into()),
            nonce,
        });
        let approve_req = approve
            .sign(&lead, nonce, None, None, Chain::Testnet)
            .await
            .unwrap();
        assert_eq!(
            validate_action_request(&approve_req, Chain::Testnet).unwrap(),
            lead.address()
        );
        assert!(validate_action_request(&approve_req, Chain::Mainnet).is_err());

        // Multisig validator delist vote round-trips JSON and validates on the signed chain
        let multi: MultiSigAction = multisig_collect_signatures(
            lead.address(),
            multisig_addr,
            [&lead, &cosigner].into_iter(),
            std::iter::empty(),
            Action::ValidatorL1Vote(ValidatorL1Vote {
                delist: "PNUT".into(),
            }),
            nonce,
            Chain::Mainnet,
        )
        .await
        .unwrap();
        let multi_req = multisig_lead_msg(&lead, multi, nonce, None, None, Chain::Mainnet)
            .await
            .unwrap();
        let multi_json = serde_json::to_string_pretty(&multi_req).unwrap();
        let parsed_multi: ActionRequest = serde_json::from_str(&multi_json).unwrap();
        assert_eq!(parsed_multi.nonce, nonce);
        assert_eq!(
            validate_action_request(&parsed_multi, Chain::Mainnet).unwrap(),
            lead.address()
        );
        // Wrong chain must be rejected
        assert!(validate_action_request(&parsed_multi, Chain::Testnet).is_err());

        // Corrupted outerSigner must be rejected
        let mut tampered = parsed_multi.clone();
        if let Action::MultiSig(ref mut inner) = tampered.action {
            inner.payload = MultiSigPayload {
                outer_signer: cosigner.address().to_string().to_lowercase(),
                ..inner.payload.clone()
            };
        }
        assert!(validate_action_request(&tampered, Chain::Mainnet).is_err());
    }

    #[test]
    fn parses_submit_and_to_multisig_presign_flags() {
        use clap::Parser;

        use crate::{Cli, Command};

        let Command::Submit(submit) = Cli::try_parse_from([
            "hypecli",
            "submit",
            "--chain",
            "testnet",
            "--curl",
            "payload.json",
        ])
        .unwrap()
        .command
        .unwrap() else {
            panic!("expected submit command");
        };
        assert_eq!(submit.chain, Chain::Testnet);
        assert!(submit.curl);
        assert_eq!(submit.input, Some(PathBuf::from("payload.json")));

        let Command::Submit(stdin_submit) = Cli::try_parse_from(["hypecli", "submit"])
            .unwrap()
            .command
            .unwrap()
        else {
            panic!("expected submit command");
        };
        assert_eq!(stdin_submit.chain, Chain::Mainnet);
        assert!(!stdin_submit.curl);
        assert!(stdin_submit.input.is_none());

        let addr = "0x1111111111111111111111111111111111111111";
        assert!(
            Cli::try_parse_from([
                "hypecli",
                "to-multisig",
                "--authorized-user",
                addr,
                "--threshold",
                "1",
                "--presign",
                "2026-12-01 20:30:30",
                "--curl",
            ])
            .is_ok()
        );
        assert!(
            Cli::try_parse_from([
                "hypecli",
                "to-multisig",
                "--authorized-user",
                addr,
                "--threshold",
                "1",
                "--curl",
            ])
            .is_err()
        );
    }
}
