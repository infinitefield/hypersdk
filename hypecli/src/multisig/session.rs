//! Multisig signing engine: collects local and P2P signatures for a proposal
//! and submits the multisig action.

use std::time::Duration;

use alloy::signers::Signer;
use hypersdk::{
    Address,
    hypercore::{
        self, Signature,
        api::{self, Action, MultiSigAction, MultiSigPayload},
    },
};
use indicatif::{ProgressBar, ProgressStyle};
use iroh::{SecretKey, protocol::Router};
use tokio::{io::AsyncReadExt, signal::ctrl_c, sync::mpsc::unbounded_channel};

use crate::utils;

/// Animation strings for the connecting spinner.
const CONNECTING_STRINGS: &[&str] = &[
    "Connecting",
    "COnnecting",
    "CoNnecting",
    "ConNecting",
    "ConnEcting",
    "ConneCting",
    "ConnecTing",
    "ConnectIng",
    "ConnectiNg",
    "ConnectinG",
];

/// A spinner shown while the gossip endpoint connects.
pub(super) fn connecting_spinner() -> ProgressBar {
    let pb = ProgressBar::new_spinner();
    pb.enable_steady_tick(Duration::from_millis(100));
    pb.set_style(
        ProgressStyle::with_template("{spinner} {msg}")
            .unwrap()
            .tick_strings(CONNECTING_STRINGS),
    );
    pb
}

/// Collect signatures from authorized signers and build the signed multisig `ActionRequest`.
///
/// Diagnostic and interactive prompts are written to stderr so stdout remains clean
/// for presigned JSON/curl output.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn sign_multisig_action(
    multi_sig_addr: Address,
    chain: hypercore::Chain,
    signers: Vec<Box<dyn Signer + Send + Sync>>,
    inner_action: Action,
    nonce: u64,
    multisig_config: &hypersdk::hypercore::MultiSigConfig,
    local: bool,
    trezor_args: &crate::trezor::TrezorArgs,
) -> anyhow::Result<api::ActionRequest> {
    let lead_signer = signers
        .first()
        .ok_or_else(|| anyhow::anyhow!("no signers found"))?;

    let action = MultiSigPayload {
        multi_sig_user: multi_sig_addr.to_string().to_lowercase(),
        outer_signer: lead_signer.address().to_string().to_lowercase(),
        action: Box::new(inner_action),
    };
    validate_proposal(&action, multi_sig_addr, &multisig_config.authorized_users)?;

    let mut signatures = vec![];
    let mut signed_addresses: Vec<Address> = Vec::new();

    for signer in &signers {
        if multisig_config.authorized_users.contains(&signer.address())
            && !signed_addresses.contains(&signer.address())
        {
            eprintln!(
                "Using local signer {} to sign message:\n{action:#?}",
                signer.address()
            );
            let signature = action.sign(signer, nonce, chain).await?;
            record_signature(
                &action,
                signature,
                nonce,
                chain,
                &multisig_config.authorized_users,
                &mut signatures,
                &mut signed_addresses,
            )?;
        }
    }

    if !local && signatures.len() < multisig_config.threshold {
        collect_remote_signatures(
            &action,
            &mut signatures,
            &mut signed_addresses,
            nonce,
            chain,
            multi_sig_addr,
            multisig_config,
            trezor_args,
        )
        .await?;
    }
    if signatures.len() < multisig_config.threshold {
        anyhow::bail!(
            "not enough local signers: have {} but need {}",
            signatures.len(),
            multisig_config.threshold
        );
    }

    let multi_sig_action = MultiSigAction {
        signature_chain_id: chain.arbitrum_id().to_owned(),
        signatures,
        payload: action,
    };

    hypercore::signing::multisig_lead_msg(lead_signer, multi_sig_action, nonce, None, None, chain)
        .await
}

#[allow(clippy::too_many_arguments)]
async fn collect_remote_signatures(
    action: &MultiSigPayload,
    signatures: &mut Vec<Signature>,
    signed_addresses: &mut Vec<Address>,
    nonce: u64,
    chain: hypercore::Chain,
    multi_sig_addr: Address,
    multisig_config: &hypersdk::hypercore::MultiSigConfig,
    trezor_args: &crate::trezor::TrezorArgs,
) -> anyhow::Result<()> {
    let key = SecretKey::generate();

    let pb = connecting_spinner();

    let (endpoint, ticket) = utils::start_gossip(key, true).await?;

    pb.finish_and_clear();

    let pb = ProgressBar::new(multisig_config.threshold as u64);
    pb.set_style(ProgressStyle::with_template("{msg}\nAuthorized {pos}/{len}").unwrap());
    pb.set_position(signatures.len() as u64);

    while signatures.len() < multisig_config.threshold {
        eprintln!(
            "Swap hardware wallet and press Enter to scan, or any other key to wait for P2P peers."
        );
        let mut input = [0u8; 1];
        let _ = tokio::io::stdin().read_exact(&mut input).await;
        if input[0] != b'\n' {
            break;
        }
        let new_signers = utils::scan_hw_signers(
            trezor_args,
            &multisig_config.authorized_users,
            signed_addresses,
        )
        .await?;
        if new_signers.is_empty() {
            eprintln!("No new hardware wallets found.");
            continue;
        }
        for signer in &new_signers {
            eprintln!("Found new signer {}", signer.address());
            let signature = action.sign(signer, nonce, chain).await?;
            if record_signature(
                action,
                signature,
                nonce,
                chain,
                &multisig_config.authorized_users,
                signatures,
                signed_addresses,
            )? {
                pb.inc(1);
            }
        }
    }

    let (tx, mut rx) = unbounded_channel();
    let router = Router::builder(endpoint)
        .accept(
            proto::ALPN,
            proto::Serve((nonce, action.clone(), tx.clone())),
        )
        .spawn();

    let mut msgs = String::new();

    use std::fmt::Write;

    while signatures.len() < multisig_config.threshold {
        pb.set_message(format!(
            "Authorized users: {:?}\n{msgs}\nhypecli multisig sign --multi-sig-addr {} --chain {} --connect {}",
            multisig_config.authorized_users, multi_sig_addr, chain, ticket
        ));

        tokio::select! {
            _ = ctrl_c() => {
                router.shutdown().await?;
                anyhow::bail!("multisig signing cancelled");
            }
            Some(signature) = rx.recv() => {
                writeln!(&mut msgs, "> Receive signature {signature}")?;
                match record_signature(action, signature, nonce, chain, &multisig_config.authorized_users,
                    signatures, signed_addresses) {
                    Ok(true) => pb.inc(1),
                    Ok(false) => writeln!(&mut msgs, "> Ignored duplicate signer")?,
                    Err(err) => {
                        let _ = writeln!(&mut msgs, ">X unable to verify signature: {err}");
                    }
                }
            }
        }
    }

    pb.finish_and_clear();
    router.shutdown().await?;

    Ok(())
}

pub(super) fn validate_proposal(
    action: &MultiSigPayload,
    expected_account: Address,
    authorized_users: &[Address],
) -> anyhow::Result<()> {
    let account: Address = action.multi_sig_user.parse()?;
    anyhow::ensure!(
        account == expected_account,
        "proposal targets {account}, expected {expected_account}"
    );
    let lead: Address = action.outer_signer.parse()?;
    anyhow::ensure!(
        authorized_users.contains(&lead),
        "proposal leader {lead} is not an authorized signer"
    );
    Ok(())
}

/// Count each authorized address once, regardless of which transport delivered it.
fn record_signature(
    action: &MultiSigPayload,
    signature: Signature,
    nonce: u64,
    chain: hypercore::Chain,
    authorized_users: &[Address],
    signatures: &mut Vec<Signature>,
    signed_addresses: &mut Vec<Address>,
) -> anyhow::Result<bool> {
    let address = action.recover(&signature, nonce, chain)?;
    anyhow::ensure!(
        authorized_users.contains(&address),
        "signature from unauthorized user {address}"
    );
    if signed_addresses.contains(&address) {
        return Ok(false);
    }
    signatures.push(signature);
    signed_addresses.push(address);
    Ok(true)
}

pub(super) mod proto {
    use bytes::{Bytes, BytesMut};
    use futures::{SinkExt, StreamExt};
    use hypersdk::hypercore::{Signature, api::MultiSigPayload};
    use iroh::{endpoint::Connection, protocol::ProtocolHandler};
    use serde::{Deserialize, Serialize};
    use tokio::sync::mpsc::UnboundedSender;
    use tokio_util::codec::{self, FramedRead, FramedWrite, LengthDelimitedCodec};

    pub const ALPN: &[u8] = b"/hypersdk-multisig/0";

    /// Messages exchanged over the gossip network during multi-sig coordination.
    #[derive(Serialize, Deserialize)]
    pub enum Message {
        /// We need to write something when opening the connection
        ///
        /// https://docs.rs/iroh/latest/iroh/endpoint/struct.Connection.html#method.accept_bi
        Hello,
        /// A proposed action with its nonce that needs to be signed.
        Action(u64, MultiSigPayload),
        /// A signature from an authorized signer.
        Signature(Signature),
    }

    #[derive(Default)]
    pub struct Codec {
        inner: LengthDelimitedCodec,
    }

    impl codec::Decoder for Codec {
        type Item = Message;
        type Error = anyhow::Error;

        fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Self::Item>, Self::Error> {
            let payload = match self.inner.decode(src)? {
                Some(data) => data,
                None => {
                    return Ok(None);
                }
            };

            let msg = rmp_serde::from_slice(&payload)?;
            Ok(Some(msg))
        }
    }

    impl codec::Encoder<Message> for Codec {
        type Error = anyhow::Error;

        fn encode(&mut self, item: Message, dst: &mut BytesMut) -> Result<(), Self::Error> {
            let msg = rmp_serde::to_vec(&item)?;
            self.inner.encode(Bytes::from(msg), dst)?;
            Ok(())
        }
    }

    #[derive(Debug, Clone)]
    pub struct Serve(pub (u64, MultiSigPayload, UnboundedSender<Signature>));

    impl ProtocolHandler for Serve {
        fn accept(
            &self,
            connection: Connection,
        ) -> impl Future<Output = Result<(), iroh::protocol::AcceptError>> + Send {
            let (nonce, action, tx) = self.clone().0;
            async move {
                let (send, recv) = connection.accept_bi().await?;

                let mut read = FramedRead::new(recv, Codec::default());
                let mut write = FramedWrite::new(send, Codec::default());

                let _ = write.send(Message::Action(nonce, action)).await;
                loop {
                    match read.next().await {
                        Some(Ok(Message::Signature(sig))) => {
                            let _ = tx.send(sig);
                        }
                        Some(Ok(Message::Hello)) => {}
                        None => break Ok(()),
                        _ => {
                            eprintln!("received unexpected msg");
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy::signers::local::PrivateKeySigner;
    use hypercore::Chain;

    fn payload(lead: Address) -> MultiSigPayload {
        MultiSigPayload {
            multi_sig_user: "0x1111111111111111111111111111111111111111".into(),
            outer_signer: lead.to_string().to_lowercase(),
            action: Box::new(Action::Noop),
        }
    }

    #[test]
    fn proposal_must_target_requested_wallet_and_authorized_leader() {
        let signer = PrivateKeySigner::random();
        let proposal = payload(signer.address());
        let account = proposal.multi_sig_user.parse().unwrap();
        validate_proposal(&proposal, account, &[signer.address()]).unwrap();
        assert!(validate_proposal(&proposal, Address::ZERO, &[signer.address()]).is_err());
        assert!(validate_proposal(&proposal, account, &[Address::ZERO]).is_err());
    }

    #[test]
    fn repeated_and_unauthorized_signatures_do_not_advance_threshold() {
        let first = PrivateKeySigner::random();
        let second = PrivateKeySigner::random();
        let outsider = PrivateKeySigner::random();
        let action = payload(first.address());
        let authorized = [first.address(), second.address()];
        let mut signatures = Vec::new();
        let mut addresses = Vec::new();
        let nonce = 1_700_000_000_000;
        let first_sig = action.sign_sync(&first, nonce, Chain::Mainnet).unwrap();
        assert!(
            record_signature(
                &action,
                first_sig,
                nonce,
                Chain::Mainnet,
                &authorized,
                &mut signatures,
                &mut addresses
            )
            .unwrap()
        );
        assert!(
            !record_signature(
                &action,
                first_sig,
                nonce,
                Chain::Mainnet,
                &authorized,
                &mut signatures,
                &mut addresses
            )
            .unwrap()
        );
        assert!(
            record_signature(
                &action,
                action.sign_sync(&outsider, nonce, Chain::Mainnet).unwrap(),
                nonce,
                Chain::Mainnet,
                &authorized,
                &mut signatures,
                &mut addresses
            )
            .is_err()
        );
        let mut malformed = first_sig;
        malformed.v = 2;
        assert!(
            record_signature(
                &action,
                malformed,
                nonce,
                Chain::Mainnet,
                &authorized,
                &mut signatures,
                &mut addresses
            )
            .is_err()
        );
        assert_eq!(signatures.len(), 1);
        assert_eq!(addresses, [first.address()]);
        assert!(
            record_signature(
                &action,
                action.sign_sync(&second, nonce, Chain::Mainnet).unwrap(),
                nonce,
                Chain::Mainnet,
                &authorized,
                &mut signatures,
                &mut addresses
            )
            .unwrap()
        );
        assert_eq!(signatures.len(), 2);
        assert_eq!(addresses, authorized);
    }

    #[tokio::test]
    async fn sign_multisig_action_presigns_validator_and_user_signed_actions_for_given_nonce() {
        let lead = PrivateKeySigner::random();
        let cosigner = PrivateKeySigner::random();
        let account: Address = "0x1111111111111111111111111111111111111111"
            .parse()
            .unwrap();
        let config = hypercore::MultiSigConfig {
            authorized_users: vec![lead.address(), cosigner.address()],
            threshold: 2,
        };
        let nonce = crate::presign::parse_presign_nonce("2026-12-01 20:30:30").unwrap();
        let trezor = crate::trezor::TrezorArgs::default();

        let actions = [
            Action::ValidatorL1Vote(api::ValidatorL1Vote {
                delist: "PNUT".into(),
            }),
            Action::ApproveAgent(api::ApproveAgent {
                signature_chain_id: Chain::Mainnet.arbitrum_id().to_owned(),
                hyperliquid_chain: Chain::Mainnet,
                agent_address: Address::repeat_byte(0xab),
                agent_name: Some("publisher".into()),
                nonce,
            }),
        ];

        for action in actions {
            let signers: Vec<Box<dyn Signer + Send + Sync>> =
                vec![Box::new(lead.clone()), Box::new(cosigner.clone())];
            let request = sign_multisig_action(
                account,
                Chain::Mainnet,
                signers,
                action,
                nonce,
                &config,
                true,
                &trezor,
            )
            .await
            .unwrap();

            assert_eq!(request.nonce, nonce);
            let json = serde_json::to_string_pretty(&request).unwrap();
            let decoded: api::ActionRequest = serde_json::from_str(&json).unwrap();
            assert_eq!(
                crate::presign::validate_action_request(&decoded, Chain::Mainnet).unwrap(),
                lead.address()
            );
            let Action::MultiSig(multi) = decoded.action else {
                panic!("expected MultiSig action");
            };
            assert_eq!(multi.signatures.len(), 2);
            assert_eq!(
                multi
                    .payload
                    .recover(&multi.signatures[0], nonce, Chain::Mainnet)
                    .unwrap(),
                lead.address()
            );
            assert_eq!(
                multi
                    .payload
                    .recover(&multi.signatures[1], nonce, Chain::Mainnet)
                    .unwrap(),
                cosigner.address()
            );
        }
    }
}
