//! Multi-signature transaction commands for hypecli.
//!
//! Supports sending assets, USD transfers, and spot transfers through a multisig wallet
//! using P2P peer coordination via iroh.

use std::io::{Write, stdout};

use alloy::signers::Signer;
use clap::{Args, Subcommand};
use futures::{SinkExt, StreamExt};
use hypersdk::{
    Address, Decimal,
    hypercore::{
        AssetTarget, HttpClient,
        api::{self, Action, ConvertToMultiSigUser, SignersConfig},
    },
};
use iroh::SecretKey;
use iroh_tickets::endpoint::EndpointTicket;
use tokio::io::{AsyncReadExt, stdin};
use tokio_util::codec::{FramedRead, FramedWrite};

use crate::{
    SignerArgs,
    presign::{PresignArgs, format_nonce_utc},
    utils::{self, find_signers},
};

pub(crate) mod session;

use session::{connecting_spinner, proto, sign_multisig_action, validate_proposal};

/// Multi-sig commands regardless of your location.
///
/// This commands setups up a peer-to-peer communication
/// to allow for decentralized multi-sig.
#[derive(Subcommand)]
pub enum MultiSigCmd {
    Sign(MultiSigSign),
    Update(UpdateMultiSigCmd),
    SendAsset(MultiSigSendAsset),
    ConvertToNormalUser(ToNormalUserCmd),
}

impl MultiSigCmd {
    pub async fn run(self) -> anyhow::Result<()> {
        match self {
            MultiSigCmd::Sign(cmd) => cmd.run().await,
            MultiSigCmd::SendAsset(cmd) => cmd.run().await,
            MultiSigCmd::ConvertToNormalUser(cmd) => cmd.run().await,
            MultiSigCmd::Update(cmd) => cmd.run().await,
        }
    }
}

/// Command to initiate sending an asset via multi-sig.
///
/// This command creates a multi-sig transaction proposal to send assets from
/// a multi-sig wallet. It uses peer-to-peer gossip to coordinate signatures
/// from authorized signers.
#[derive(Args, derive_more::Deref)]
pub struct MultiSigSendAsset {
    #[deref]
    #[command(flatten)]
    pub common: SignerArgs,
    /// Multi-sig wallet address.
    #[arg(long)]
    pub multi_sig_addr: Address,
    /// Destination address.
    #[arg(long)]
    pub to: Address,
    /// Token to send (symbol name, e.g., "USDC", "HYPE").
    #[arg(long)]
    pub token: String,
    /// Amount to send.
    #[arg(long)]
    pub amount: Decimal,
    /// Source DEX. Can be "spot" or a dex name.
    #[arg(long)]
    pub source: Option<AssetTarget>,
    /// Destination DEX. Can be "spot" or a dex name.
    #[arg(long)]
    pub dest: Option<AssetTarget>,
    /// Sign and submit using only local signers, without starting P2P gossip.
    #[arg(long)]
    pub local: bool,
    #[command(flatten)]
    pub presign: PresignArgs,
}

impl MultiSigSendAsset {
    pub async fn run(self) -> anyhow::Result<()> {
        crate::send::SendCmd::from(self).run().await
    }
}

/// Command to sign a multi-sig transaction proposal.
///
/// This command connects to a peer who initiated a multi-sig transaction
/// and signs the proposed action if approved. Uses peer-to-peer gossip
/// for decentralized coordination.
#[derive(Args, derive_more::Deref)]
pub struct MultiSigSign {
    #[deref]
    #[command(flatten)]
    pub common: SignerArgs,
    /// Endpoint ticket to connect to the transaction initiator.
    #[arg(long)]
    pub connect: EndpointTicket,
    /// Multi-sig wallet address.
    #[arg(long)]
    pub multi_sig_addr: Address,
}

impl MultiSigSign {
    pub async fn run(self) -> anyhow::Result<()> {
        sign(self).await
    }
}

/// Command to convert a multi-signature user back to a normal user.
///
/// This command uses peer-to-peer gossip to collect signatures from authorized
/// signers to convert a multisig account back to a regular single-signer account.
#[derive(Args, derive_more::Deref)]
pub struct ToNormalUserCmd {
    #[deref]
    #[command(flatten)]
    pub common: SignerArgs,
    /// Multi-sig wallet address.
    #[arg(long)]
    pub multi_sig_addr: Address,
    /// Sign and submit using only local signers, without starting P2P gossip.
    #[arg(long)]
    pub local: bool,
    #[command(flatten)]
    pub presign: PresignArgs,
}

impl ToNormalUserCmd {
    pub async fn run(self) -> anyhow::Result<()> {
        let announce = format!(
            "Converting multisig account {} to normal user",
            self.multi_sig_addr
        );
        // Empty to convert to normal user
        let signers = SignersConfig {
            authorized_users: vec![],
            threshold: 0,
        };
        convert_multisig(
            &self.common,
            self.multi_sig_addr,
            self.local,
            &self.presign,
            signers,
            Some(announce),
        )
        .await
    }
}

/// Update the multi-sig user.
#[derive(Args, derive_more::Deref)]
pub struct UpdateMultiSigCmd {
    #[deref]
    #[command(flatten)]
    common: SignerArgs,

    /// Authorized signer addresses (comma-separated)
    #[arg(long, required = true)]
    authorized_user: Vec<Address>,

    /// Signature threshold (number of signatures required)
    #[arg(long)]
    threshold: usize,

    /// Multi-sig wallet address.
    #[arg(long)]
    multi_sig_addr: Address,

    /// Sign and submit using only local signers, without starting P2P gossip.
    #[arg(long)]
    local: bool,

    #[command(flatten)]
    presign: PresignArgs,
}

impl UpdateMultiSigCmd {
    pub async fn run(self) -> anyhow::Result<()> {
        let signers = SignersConfig {
            authorized_users: self.authorized_user,
            threshold: self.threshold,
        };
        convert_multisig(
            &self.common,
            self.multi_sig_addr,
            self.local,
            &self.presign,
            signers,
            None,
        )
        .await
    }
}

impl From<MultiSigSendAsset> for crate::send::SendCmd {
    fn from(cmd: MultiSigSendAsset) -> Self {
        Self {
            signer: crate::action::ActionArgs {
                signer: cmd.common,
                multi_sig_addr: Some(cmd.multi_sig_addr),
                local: cmd.local,
                presign: cmd.presign,
            },
            token: cmd.token,
            amount: cmd.amount,
            destination: Some(cmd.to),
            from: cmd.source.unwrap_or(AssetTarget::Perp),
            to: cmd.dest.unwrap_or(AssetTarget::Perp),
            from_subaccount: None,
        }
    }
}

/// Replace the multisig's signer set; an empty set converts it to a normal user.
async fn convert_multisig(
    common: &SignerArgs,
    multi_sig_addr: Address,
    local: bool,
    presign: &PresignArgs,
    signers_config: SignersConfig,
    announce: Option<String>,
) -> anyhow::Result<()> {
    let hl = HttpClient::new(common.chain);
    let multisig_config = hl
        .multi_sig_config(multi_sig_addr)
        .await?
        .ok_or_else(|| anyhow::anyhow!("{multi_sig_addr} is not a multisig account"))?;
    let signers = find_signers(common, &multisig_config.authorized_users).await?;

    for s in &signers {
        if presign.is_enabled() {
            eprintln!("Using signer {}", s.address());
        } else {
            println!("Using signer {}", s.address());
        }
    }
    if let Some(announce) = announce {
        if presign.is_enabled() {
            eprintln!("{announce}");
        } else {
            println!("{announce}");
        }
    }

    let nonce = presign.nonce_or_now();

    let action = Action::from(ConvertToMultiSigUser {
        signature_chain_id: hl.chain().arbitrum_id().to_owned(),
        hyperliquid_chain: hl.chain(),
        signers: signers_config,
        nonce,
    });

    let req = sign_multisig_action(
        multi_sig_addr,
        hl.chain(),
        signers,
        action,
        nonce,
        &multisig_config,
        local,
        &common.trezor,
    )
    .await?;

    if presign.is_enabled() {
        presign.emit(&req, hl.chain())?;
        return Ok(());
    }

    match hl.send(req).await? {
        api::Response::Ok(response) => api::Response::Ok(response).into_default()?,
        api::Response::Err(err) => anyhow::bail!("{err}"),
    }
    println!("Success");
    Ok(())
}

async fn sign(cmd: MultiSigSign) -> anyhow::Result<()> {
    let multisig_config = HttpClient::new(cmd.chain)
        .multi_sig_config(cmd.multi_sig_addr)
        .await?
        .ok_or_else(|| anyhow::anyhow!("{} is not a multisig account", cmd.multi_sig_addr))?;
    let signers = find_signers(&cmd.common, &multisig_config.authorized_users).await?;
    let key = SecretKey::generate();

    for s in &signers {
        println!("Signer found using {}", s.address());
    }

    let pb = connecting_spinner();

    let (endpoint, _ticket) = utils::start_gossip(key, true).await?;

    let addr = cmd.connect.endpoint_addr();
    let conn = endpoint.connect(addr.clone(), proto::ALPN).await?;

    pb.finish_and_clear();

    let (send, recv) = conn.open_bi().await?;

    let mut read = FramedRead::new(recv, proto::Codec::default());
    let mut write = FramedWrite::new(send, proto::Codec::default());

    let _ = write.send(proto::Message::Hello).await;

    match read.next().await {
        Some(Ok(proto::Message::Action(nonce, action))) => {
            validate_proposal(
                &action,
                cmd.multi_sig_addr,
                &multisig_config.authorized_users,
            )?;
            println!("Nonce: {} ({})", nonce, format_nonce_utc(nonce));
            println!("{:#?}", action);
            print!("Accept (y/n)? ");
            let _ = stdout().flush();
            let mut input = [0u8; 1];
            let _ = stdin().read_exact(&mut input).await;
            if input[0] == b'y' {
                let mut signed_addresses: Vec<Address> = Vec::new();
                for signer in &signers {
                    let signature = action.sign(signer, nonce, cmd.chain).await?;
                    println!("Signed with {}", signer.address());
                    signed_addresses.push(signer.address());
                    write.send(proto::Message::Signature(signature)).await?;
                }
                loop {
                    println!(
                        "Swap hardware wallet and press Enter to scan, or any other key to finish."
                    );
                    let mut swap_input = [0u8; 1];
                    let _ = stdin().read_exact(&mut swap_input).await;
                    if swap_input[0] != b'\n' {
                        break;
                    }
                    let new_signers = utils::scan_hw_signers(
                        &cmd.common.trezor,
                        &multisig_config.authorized_users,
                        &signed_addresses,
                    )
                    .await?;
                    if new_signers.is_empty() {
                        println!("No new hardware wallets found.");
                        continue;
                    }
                    for signer in &new_signers {
                        let signature = action.sign(signer, nonce, cmd.chain).await?;
                        println!("Signed with {}", signer.address());
                        signed_addresses.push(signer.address());
                        write.send(proto::Message::Signature(signature)).await?;
                    }
                }
            } else {
                println!("Rejected");
            }
        }
        _ => {
            anyhow::bail!("peer did not send a multisig proposal");
        }
    }

    conn.closed().await;
    endpoint.close().await;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    use crate::{Cli, Command};

    #[test]
    fn top_level_and_legacy_normal_user_commands_accept_the_same_options() {
        let address = "0x1111111111111111111111111111111111111111";
        let options = [
            "--multi-sig-addr",
            address,
            "--chain",
            "testnet",
            "--local",
            "--presign",
            "2026-12-01 20:30:30",
            "--curl",
        ];

        let mut top_level = vec!["hypecli", "to-normal-user"];
        top_level.extend(options);
        let Command::ToNormalUser(top_level) =
            Cli::try_parse_from(top_level).unwrap().command.unwrap()
        else {
            panic!("expected top-level to-normal-user command");
        };

        let mut legacy = vec!["hypecli", "multisig", "convert-to-normal-user"];
        legacy.extend(options);
        let Command::Multisig(MultiSigCmd::ConvertToNormalUser(legacy)) =
            Cli::try_parse_from(legacy).unwrap().command.unwrap()
        else {
            panic!("expected legacy convert-to-normal-user command");
        };

        assert_eq!(top_level.multi_sig_addr, legacy.multi_sig_addr);
        assert_eq!(top_level.chain, legacy.chain);
        assert_eq!(top_level.local, legacy.local);
        assert_eq!(top_level.presign.presign, Some(1_796_157_030_000));
        assert_eq!(legacy.presign.presign, Some(1_796_157_030_000));
        assert!(top_level.presign.curl);
        assert!(legacy.presign.curl);

        let Command::Multisig(MultiSigCmd::Update(update)) = Cli::try_parse_from([
            "hypecli",
            "multisig",
            "update",
            "--multi-sig-addr",
            address,
            "--authorized-user",
            address,
            "--threshold",
            "1",
            "--presign",
            "2026-12-01 20:30:30",
            "--curl",
        ])
        .unwrap()
        .command
        .unwrap() else {
            panic!("expected multisig update command");
        };
        assert_eq!(update.presign.presign, Some(1_796_157_030_000));
        assert!(update.presign.curl);
    }
}
